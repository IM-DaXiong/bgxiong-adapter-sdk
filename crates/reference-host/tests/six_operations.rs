use bgx_adapter_v2_ports::wire::Invocation;
use bgx_adapter_v2_reference_host::{
    checkpoint::{CheckpointStore, SnapshotPolicy},
    config::*,
    credential::DevelopmentSecret,
    dispatch::{EventFuture, EventSink},
    media::*,
    policy::DevelopmentNetworkGrant,
    ReferenceHost,
};
use bgx_adapter_v2_transport::{Control, Options};
use bgx_adapter_v2_validator::{
    capabilities::{Binding, CapabilityRef},
    hash_bytes,
    package::TrustContext,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

const KEY: &str = "explicit-six-operation-test-key";
struct Fixture {
    _source: tempfile::TempDir,
    package_a: tempfile::TempDir,
    package_b: tempfile::TempDir,
    sdk: PathBuf,
}
fn build(directory: &Path, args: &[&str]) {
    let mut command = std::process::Command::new("cargo");
    command.current_dir(directory).args(args);
    // Guest fixtures have their own temporary workspace; the SDK worker may use
    // an explicit toolchain-isolated target directory supplied by the test runner.
    if args.contains(&"wasm32-wasip2") || args.contains(&"generate-lockfile") {
        command.env_remove("CARGO_TARGET_DIR");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
fn fixture() -> &'static Fixture {
    static FIXTURE: OnceLock<Fixture> = OnceLock::new();
    FIXTURE.get_or_init(||{
        let sdk=Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        build(&sdk,&["build","--locked","--offline","-p","bgx-adapter-v2-runtime","--bin","bgx-adapter-v2-worker"]);
        let source=tempfile::tempdir().unwrap();fs::create_dir(source.path().join("src")).unwrap();
        let sdk_crate=sdk.join("sdk/rust").to_str().unwrap().replace('\\',"/");let sdk_crate=sdk_crate.strip_prefix("//?/").unwrap_or(&sdk_crate);
        fs::write(source.path().join("Cargo.toml"),format!("[workspace]\n[package]\nname='six-operation-guest'\nversion='1.0.0'\nedition='2021'\n[lib]\ncrate-type=['cdylib']\n[dependencies]\nbgx-adapter-v2-sdk={{path='{sdk_crate}'}}\nserde_json={{version='=1.0.149',default-features=false,features=['alloc']}}\n[profile.release]\npanic='abort'\n")).unwrap();
        let examples:Value=serde_json::from_str(include_str!("../../../examples/capabilities.json")).unwrap();
        let config=json!({"type":"object","properties":{"endpointBaseUrl":{"type":"string"},"credentialRef":{"type":"string"}},"required":["endpointBaseUrl","credentialRef"],"additionalProperties":false}).to_string();
        let input=json!({"type":"object","properties":{"prompt":{"type":"string"},"strength":{"type":"number","minimum":0,"maximum":1},"source":{"type":"object","properties":{"mediaId":{"type":"string"}},"required":["mediaId"],"additionalProperties":false}},"required":["prompt","strength"],"additionalProperties":false}).to_string();
        let mut contracts=vec![];
        for (index,name) in ["sync","async","classify","prepared"].iter().enumerate(){
            let mut c=examples["capabilities"][usize::from(index==1)].clone();c["localId"]=json!(name);c["transportSlot"]=json!(if index>=2{"generic"}else{"video"});
            c["capabilityKey"]=json!(match index {2=>"local.six/classify",3=>"local.six/prepared",_=>"video.generate"});c["operations"][0]["id"]=json!(format!("local.six/{name}"));
            c["operations"][0]["execution"]["streaming"]=json!(index==0);c["operations"][0]["execution"]["cancellation"]=json!("remote");
            c["operations"][0]["mediaSlots"]=json!([{"role":"source","inputPointer":"/source","mediaKind":"image","minCount":0,"maxCount":null}]);
            if index==0{c["operations"][0]["outputSlots"]=json!([{"role":"artifact","kind":"file","minCount":1,"maxCount":null}]);}
            for schema in c["schemas"].as_array_mut().unwrap(){if schema["id"]=="config"{schema["schemaJson"]=json!(config);schema["digest"]=json!(hash_bytes(config.as_bytes()));}if schema["id"]=="input"{schema["schemaJson"]=json!(input);schema["digest"]=json!(hash_bytes(input.as_bytes()));}}
            c["configurationSchema"]["digest"]=json!(hash_bytes(config.as_bytes()));c["operations"][0]["inputSchema"]["digest"]=json!(hash_bytes(input.as_bytes()));
            if index == 3 {
                c["operations"][0]["inputProfile"] = json!("operation-input-v1");
                c["operations"][0]["uiSchema"]["controls"] = json!([
                    {"fieldPointer":"/prompt","widget":"text","label":"Prompt","description":"","group":""},
                    {"fieldPointer":"/strength","widget":"number","label":"Strength","description":"","group":""}
                ]);
            }
            contracts.push(c);
        }
        fs::write(source.path().join("src/capabilities.json"),json!({"schemaVersion":2,"pluginId":"local.six","pluginVersion":"1.0.0","capabilityContracts":contracts}).to_string()).unwrap();
        let guest=r###"
#![no_std]
extern crate alloc;
use alloc::{format,string::{String,ToString},vec::Vec};
use bgx_adapter_v2_sdk::{*,host,guest};use serde_json::{json,Value};
struct Guest;
fn call<T:serde_json::value::Index>(_:T){} // replaced below; no private host API
fn http(host:&mut dyn Host,config:&Value,path:&str,body:Value)->Value{
 if config["credentialRef"]=="none" {
  let plan=json!({"method":"POST","url":format!("{}{}",config["endpointBaseUrl"].as_str().unwrap(),path),"headers":[],"generatedHeaders":[],"body":body,"sink":{"kind":"buffer","maxBytes":4096},"timeoutMs":5000});
  let response:Value=host::call(host,"host-http.execute",&json!({"plan":plan,"credential":null})).unwrap();
  assert_eq!(response["status"],200);let bytes:Vec<u8>=serde_json::from_value(response["payload"]["bytes"].clone()).unwrap();return serde_json::from_slice(&bytes).unwrap()
 }
 let modes:Vec<String>=host::call(host,"host-credential.capabilities",&json!({"handle":config["credentialRef"]})).unwrap();assert!(modes.iter().any(|m|m=="bearer"));
 let signature:String=host::call(host,"host-credential.sign",&json!({"handle":config["credentialRef"],"specJson":json!({"version":1,"kind":"hmac-sha256","message":"public test message","encoding":"hex"}).to_string()})).unwrap();assert_eq!(signature.len(),64);
 let plan=json!({"method":"POST","url":format!("{}{}",config["endpointBaseUrl"].as_str().unwrap(),path),"headers":[],"generatedHeaders":[{"kind":"bearer","name":"Authorization","targetField":"Authorization"}],"body":body,"sink":{"kind":"buffer","maxBytes":4096},"timeoutMs":5000});
 let response:Value=host::call(host,"host-http.execute",&json!({"plan":plan,"credential":config["credentialRef"]})).unwrap();
 assert_eq!(response["status"],200);let bytes:Vec<u8>=serde_json::from_value(response["payload"]["bytes"].clone()).unwrap();serde_json::from_slice(&bytes).unwrap()
}
fn socket_args(config:&Value,path:&str)->Value{
 let base=config["endpointBaseUrl"].as_str().unwrap().replacen("http://","ws://",1);
 json!({"plan":{"url":format!("{base}/{path}"),"timeoutMs":5000,"maxMessageBytes":64,"headers":[],"generatedHeaders":[{"kind":"bearer","name":"Authorization","targetField":"Authorization"}]},"credential":config["credentialRef"]})
}
fn socket_probe(host:&mut dyn Host,config:&Value,mode:&str)->Value{
 if mode=="ws-feature-denied" {
   let result:Result<Value,_>=host::call(host,"host-websocket.open",&socket_args(config,"socket"));
   assert_eq!(serde_json::to_value(result.unwrap_err()).unwrap()["code"],"PERMISSION_DENIED");
   return json!({"packageValid":true,"connection":"not_checked","authentication":"not_checked","resources":"not_checked","issues":[]});
 }
 let mut denied=socket_args(config,"socket");denied["plan"]["url"]=json!("ws://127.0.0.1:1/ungranted");
 let denied:Result<Value,_>=host::call(host,"host-websocket.open",&denied);assert!(denied.is_err());
 let args=socket_args(config,"socket");
 let opened:Value=host::call(host,"host-websocket.open",&args).unwrap();
 let id=&opened["socketId"];
 let read=|h:&mut dyn Host,wait|host::call::<_,Value>(h,"host-websocket.read",&json!({"socketId":id,"timeoutMs":wait}));
 if mode=="ws-disconnect" || mode=="ws-cancel" {
   let error=read(host,0).unwrap_err();
   if mode=="ws-disconnect" {assert_eq!(serde_json::to_value(error).unwrap()["code"],"RESOURCE_UNAVAILABLE");}
 }else{
   assert_eq!(read(host,10).unwrap(),json!({"kind":"idle"}));
   let big:Result<(),_>=host::call(host,"host-websocket.write",&json!({"socketId":id,"message":{"kind":"text","text":"x".repeat(65)}}));assert!(big.is_err());
   for message in [json!({"kind":"text","text":"hello"}),json!({"kind":"binary","bytes":[0,255,73]})]{
     let _:()=host::call(host,"host-websocket.write",&json!({"socketId":id,"message":message})).unwrap();
     assert_eq!(read(host,1000).unwrap(),message);
   }
   let _:()=host::call(host,"host-websocket.close",&json!({"socketId":id})).unwrap();
 }
 assert!(read(host,1).is_err());
 json!({"packageValid":true,"connection":"ready","authentication":"ready","resources":"ready","issues":[]})
}
impl Adapter for Guest{fn invoke(request:Invocation,host:&mut dyn Host)->Response{
 let i=serde_json::to_value(&request).unwrap();let op=i["operation"].as_str().unwrap();let p:Value=serde_json::from_str(i["payloadJson"].as_str().unwrap()).unwrap();
 let _:()=host::call(host,"host-log.log",&json!({"level":"info","code":"six.operation","message":op})).unwrap();
 if p["kind"]=="operation_preflight" || p["kind"]=="operation_input_preflight" {
   let denied:Result<(),_>=host::call(host,"host-state.put",&json!({"key":"last","value":op}));assert!(denied.is_err());
 }else{
   let _:()=host::call(host,"host-state.put",&json!({"key":"last","value":op})).unwrap();let saved:Option<String>=host::call(host,"host-state.get",&json!({"key":"last"})).unwrap();assert_eq!(saved.as_deref(),Some(op));
 }
 let result=match op{
  "capabilities"=>serde_json::from_str(include_str!("capabilities.json")).unwrap(),
  "probe"=>{
    if p["kind"]=="submission_identity" {
      json!({"kind":"submission_identity","requestId":p["requestId"],"requestDigest":p["requestDigest"],"expectedRevision":p["expectedRevision"],"status":"ready","submissionScope":{"storeId":"fixture-durable-store","instanceId":"original-instance"}})
    } else if p["kind"]=="submission_resolution" {
      http(host,&p["configuration"],"/resolve",json!({"kind":"none"}));
      json!({"kind":"submission_resolution","requestId":p["requestId"],"requestDigest":p["requestDigest"],"expectedRevision":p["expectedRevision"],"submissionScope":p["submissionScope"],"status":"accepted","accepted":{"kind":"accepted","vendorTaskId":"real-job-one","appliedParams":null,"resumeToken":null,"usage":null}})
    } else {
    if p["kind"]=="connectivity" && i["requestId"].as_str().unwrap().starts_with("ws-") {
      socket_probe(host,&p["configuration"],i["requestId"].as_str().unwrap())
    }else if p["kind"]=="package_validation"{
      let denied:Result<Value,_>=host::call(host,"host-http.execute",&json!({"plan":{"method":"GET","url":"http://127.0.0.1/forbidden","headers":[],"generatedHeaders":[],"body":{"kind":"none"},"sink":{"kind":"buffer","maxBytes":64},"timeoutMs":100},"credential":null}));assert!(denied.is_err());
      json!({"packageValid":true,"connection":"not_checked","authentication":"not_checked","resources":"not_checked","issues":[]})
    }else if p["kind"]=="operation_input_preflight"{
      let denied:Result<Value,_>=host::call(host,"host-websocket.open",&socket_args(&p["configuration"],"socket"));assert!(denied.is_err());
      let denied:Result<Value,_>=host::call(host,"host-http.execute",&json!({"plan":{"method":"GET","url":"http://127.0.0.1/forbidden","headers":[],"generatedHeaders":[],"body":{"kind":"none"},"sink":{"kind":"buffer","maxBytes":64},"timeoutMs":100},"credential":null}));assert!(denied.is_err());
      let denied:Result<String,_>=host::call(host,"host-media.create",&json!({"kind":"file","mimeHint":"application/octet-stream"}));assert!(denied.is_err());
      let denied:Result<Value,_>=host::call(host,"host-checkpoint.read",&json!({"requestId":i["requestId"]}));assert!(denied.is_err());
      json!({"kind":"operation_input_preflight","status":"ready","requestDigest":p["requestDigest"],"material":{"effectiveSeed":"18446744073709551615","observed":p["input"]}})
    }else if p["kind"]=="operation_preflight"{
      let denied:Result<Value,_>=host::call(host,"host-http.execute",&json!({"plan":{"method":"GET","url":"http://127.0.0.1/forbidden","headers":[],"generatedHeaders":[],"body":{"kind":"none"},"sink":{"kind":"buffer","maxBytes":64},"timeoutMs":100},"credential":null}));assert!(denied.is_err());
      let denied:Result<String,_>=host::call(host,"host-media.create",&json!({"kind":"file","mimeHint":"application/octet-stream"}));assert!(denied.is_err());
      json!({"kind":"operation_preflight","status":"ready","requestDigest":p["requestDigest"],
          "specification":{"width":512,"height":512,"fps":25,"frameCount":50,"audioDurationMs":2000,"videoDurationMs":2000,"maxTailDifferenceMs":0,"audioPolicy":"preserve_driving_audio"}})
    }else{
      let denied:Result<Value,_>=host::call(host,"host-http.execute",&json!({"plan":{"method":"GET","url":"http://127.0.0.1/forbidden","headers":[],"generatedHeaders":[],"body":{"kind":"none"},"sink":{"kind":"buffer","maxBytes":64},"timeoutMs":100},"credential":null}));assert!(denied.is_err());
      http(host,&p["configuration"],"/probe",json!({"kind":"none"}));
      let config=&p["configuration"];let opened:Value=host::call(host,"host-http-stream.open",&json!({"plan":{"method":"GET","url":format!("{}/stream",config["endpointBaseUrl"].as_str().unwrap()),"headers":[],"generatedHeaders":[{"kind":"bearer","name":"Authorization","targetField":"Authorization"}],"body":{"kind":"none"},"sink":{"kind":"buffer","maxBytes":4096},"timeoutMs":5000},"credential":config["credentialRef"]})).unwrap();
      let mut bytes=Vec::new();loop{let part:Value=host::call(host,"host-http-stream.read",&json!({"streamId":opened["streamId"],"maxBytes":1024})).unwrap();bytes.extend(serde_json::from_value::<Vec<u8>>(part["bytes"].clone()).unwrap());if part["eof"]==true{break;}}
      let _:()=host::call(host,"host-http-stream.close",&json!({"streamId":opened["streamId"]})).unwrap();assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["ok"],true);
      json!({"packageValid":true,"connection":"ready","authentication":"ready","resources":"ready","issues":[]})}}
  },
  "upload"=>{let stat:Value=host::call(host,"host-media.info",&json!({"handle":p["media"]["handle"]})).unwrap();assert_eq!(stat["fileName"],p["media"]["fileName"]);let bytes:Vec<u8>=host::call(host,"host-media.read",&json!({"handle":p["media"]["handle"],"offset":"0","maxBytes":8})).unwrap();assert!(!bytes.is_empty());http(host,&p["configuration"],"/upload",json!({"kind":"media","handle":p["media"]["handle"]}));json!({"mediaId":p["media"]["id"],"uploadRef":"uploaded-source"})},
  "submit"=>{
   if p["operationId"]=="local.six/prepared" {assert_eq!(p["preparation"]["material"]["observed"],p["input"]);assert_eq!(p["preparation"]["material"]["effectiveSeed"],"18446744073709551615");}
   let remote=http(host,&p["configuration"],"/submit",json!({"kind":"bytes","bytes":p.to_string().into_bytes()}));
   if p["input"]["prompt"]=="lose-response" {panic!("simulated guest crash after real remote acceptance");}
   let checkpoint:Value=host::call(host,"host-checkpoint.read",&json!({"requestId":i["requestId"]})).unwrap();
   if p["operationId"]=="local.six/async"{
     let result=json!({"kind":"accepted","vendorTaskId":remote["job"],"appliedParams":null,"resumeToken":null,"usage":"pending"});
     let mut value:Value=serde_json::from_str(checkpoint["valueJson"].as_str().unwrap()).unwrap();let rev=value["revision"].as_str().unwrap().parse::<u64>().unwrap();value["revision"]=json!((rev+1).to_string());value["state"]=json!("accepted");value["vendorTaskId"]=remote["job"].clone();value["result"]=result.clone();
     let _:Value=host::call(host,"host-checkpoint.write",&json!({"requestId":i["requestId"],"expectedRevision":rev.to_string(),"valueJson":value.to_string()})).unwrap();result
   }else{
     let mut outputs=json!([]);
     if p["operationId"]=="local.six/sync"{
       let _:()=host::call(host,"host-stream.emit-event",&json!({"event":{"requestId":i["requestId"],"sequence":1,"type":"text_delta","payload":{"channel":"answer","text":"first real event"}}})).unwrap();
       let h:String=host::call(host,"host-media.create",&json!({"kind":"file","mimeHint":"application/octet-stream"})).unwrap();let _:()=host::call(host,"host-media.write",&json!({"handle":h,"bytes":[165,0,1]})).unwrap();let _:()=host::call(host,"host-media.finish",&json!({"handle":h})).unwrap();
       let stat:Value=host::call(host,"host-media.info",&json!({"handle":h})).unwrap();outputs=json!([{"kind":"media","role":"artifact","media":{"id":stat["id"],"handle":h,"kind":stat["kind"],"mime":stat["mime"],"fileName":stat["fileName"],"byteLength":stat["byteLength"]}}]);
       let partial:String=host::call(host,"host-media.create",&json!({"kind":"file","mimeHint":"application/octet-stream"})).unwrap();let _:()=host::call(host,"host-media.release",&json!({"handle":partial})).unwrap();
     }
     json!({"kind":"completed","vendorTaskId":null,"appliedParams":null,"outputs":outputs,"data":{"description":"ADAPTER_LABEL"},"usage":{"vendorFee":{"currency":"unavailable"}}})
   }
  },
  "query"=>{http(host,&p["configuration"],"/query",json!({"kind":"none"}));json!({"status":"succeeded","outputs":[],"data":{"description":"queried original task"},"usage":{"measurements":[{"metric":"local.six/third_party_consume_money","unit":"currency","amount":"13.2","source":"reported"},{"metric":"credits","unit":"credits","amount":"not settled","source":"reported"}]},"progress":null,"terminalFailure":null,"resumeToken":null})},
  "cancel"=>{http(host,&p["configuration"],"/cancel",json!({"kind":"none"}));json!({"outcome":"remote_requested"})},
  _=>panic!("closed transport")
 };guest::completed_response(&request,&result).unwrap()
}}
bgx_adapter_v2_sdk::export_adapter!(Guest);
"###.replace("fn call<T:serde_json::value::Index>(_:T){} // replaced below; no private host API","");
        fs::write(source.path().join("src/lib.rs"),guest.replace("ADAPTER_LABEL","adapter-a")).unwrap();
        build(source.path(),&["generate-lockfile","--offline"]);
        let make=|label:&str|{fs::write(source.path().join("src/lib.rs"),guest.replace("ADAPTER_LABEL",label)).unwrap();build(source.path(),&["build","--release","--locked","--offline","--target","wasm32-wasip2"]);
            let root=tempfile::tempdir().unwrap();let artifact=fs::read(source.path().join("target/wasm32-wasip2/release/six_operation_guest.wasm")).unwrap();fs::write(root.path().join("adapter.wasm"),&artifact).unwrap();
            let mut features=vec!["stream-events-v1","operation-preflight-v1","operation-input-preflight-v2"];
            if label=="adapter-a" { features.push("websocket-v1"); }
            let manifest=json!({"schemaVersion":2,"pluginId":"local.six","displayName":label,"version":"1.0.0","protocolRange":{"min":2,"max":2},"requiredFeatures":features,"optionalFeatures":[],"language":"rust","entry":"adapter.wasm","artifactSha256":hash_bytes(&artifact),"publisherId":null,"publisherKeyId":null,"requestedCapabilities":{"endpointPolicy":["userConfigurable","allowPrivateNetwork"],"networkHosts":[],"allowPrivateNetwork":true,"auth":["bearer","hmac-sha256"],"mediaSlots":["image","file"],"stateBytes":1024,"embeddedHeaders":[]},"limits":{"memoryBytes":67108864,"fuel":1000000000,"wallMs":5000,"outputBytes":1048576}});let bytes=serde_json::to_vec(&manifest).unwrap();fs::write(root.path().join("manifest.json"),&bytes).unwrap();fs::write(root.path().join("manifest.sha256"),format!("{} adapter.wasm\n{} manifest.json\n",hash_bytes(&artifact),hash_bytes(&bytes))).unwrap();root};
        let package_a=make("adapter-a");let package_b=make("adapter-b");Fixture{_source:source,package_a,package_b,sdk}
    })
}
fn config(workspace: DevelopmentWorkspace, origin: &str, fixture: &Fixture) -> ReferenceConfig {
    ReferenceConfig {
        workspace,
        sdk_root: fixture.sdk.clone(),
        worker: std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| fixture.sdk.join("target"))
            .join("debug")
            .join(format!(
                "bgx-adapter-v2-worker{}",
                std::env::consts::EXE_SUFFIX
            )),
        transport: Options {
            handshake_timeout: Duration::from_secs(5),
            write_timeout: Duration::from_secs(5),
            shutdown_timeout: Duration::from_secs(5),
            cancel_grace: Duration::from_millis(100),
        },
        network: DevelopmentNetworkGrant {
            origins: vec![origin.into()],
            allow_private: true,
            allow_embedded_authorization: false,
            denied_hosts: vec![],
            denied_networks: vec![],
        },
        credentials: vec![CredentialProvision {
            reference: "stable-credential".into(),
            secret: DevelopmentSecret {
                bytes: KEY.as_bytes().to_vec().into(),
                public_id: None,
                custom_header: None,
            },
            modes: BTreeSet::from(["bearer".into(), "hmac-sha256".into()]),
            origins: vec![origin.into()],
            ttl: Duration::from_secs(60),
        }],
        media_ttl: Duration::from_secs(60),
        probe: None,
        configuration_ref: "nonsecret-config".into(),
    }
}
fn fixture_trust() -> TrustContext {
    let mut trust = TrustContext::default();
    trust.supported_features.insert("stream-events-v1".into());
    trust.supported_features.insert("websocket-v1".into());
    trust
        .supported_features
        .insert("operation-preflight-v1".into());
    trust
        .supported_features
        .insert("operation-input-preflight-v2".into());
    trust
        .supported_features
        .insert("submission-resolution-v1".into());
    trust
}

fn make_host(workspace: DevelopmentWorkspace, origin: &str, path: &Path) -> ReferenceHost {
    let f = fixture();
    let package = LoadedPackage::load(path, &fixture_trust()).unwrap();
    let binding = Binding::new(
        "binding".into(),
        package.verified(),
        1,
        json!({"endpointBaseUrl":origin,"credentialRef":"stable-credential"}),
    )
    .unwrap();
    ReferenceHost::new(config(workspace, origin, f), package, binding).unwrap()
}
fn invocation(op: &str, id: &str, payload: Value, slot: &str) -> Invocation {
    serde_json::from_value(json!({"protocolVersion":2,"operation":op,"profileId":"binding","bindingId":"binding","capabilitySlot":slot,"requestId":id,"budgetMs":5000,"negotiatedVersion":2,"enabledFeatures":["stream-events-v1"],"payloadJson":payload.to_string()})).unwrap()
}
fn control() -> Control {
    Control::new(Some(Instant::now() + Duration::from_secs(30)))
}
fn data(response: &bgx_adapter_v2_ports::wire::Response) -> Value {
    let response = serde_json::to_value(response).unwrap();
    assert!(response.get("error").is_none(), "{response}");
    serde_json::from_str(response["dataJson"].as_str().unwrap()).unwrap()
}
fn submit(reference: &CapabilityRef, origin: &str) -> Value {
    json!({"schemaVersion":2,"modelId":reference.model_id,"capabilityKey":reference.capability_key,"operationId":reference.operation_id,"operationVersion":reference.operation_version,"inputSchemaDigest":reference.input_schema_digest,"input":{"prompt":"Real independent guest","strength":0.5},"media":[],"uploads":[],"configuration":{"endpointBaseUrl":origin,"credentialRef":"stable-credential"}})
}
fn task(reference: &CapabilityRef, origin: &str) -> Value {
    json!({"schemaVersion":2,"modelId":reference.model_id,"capabilityKey":reference.capability_key,"operationId":reference.operation_id,"operationVersion":reference.operation_version,"vendorTaskId":"real-job-one","resumeToken":null,"configuration":{"endpointBaseUrl":origin,"credentialRef":"stable-credential"}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn websocket_round_trip_uses_scoped_credentials_and_releases_failed_connections() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{
        accept_hdr_async,
        tungstenite::{
            handshake::server::{Request, Response},
            Message,
        },
    };

    let f = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (cancel_ready, cancel_started) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let accept = async || {
            let (connection, _) = listener.accept().await.unwrap();
            accept_hdr_async(connection, |request: &Request, response: Response| {
                assert_eq!(request.uri().path(), "/socket");
                assert_eq!(
                    request.headers()["authorization"].to_str().unwrap(),
                    format!("Bearer {KEY}")
                );
                Ok(response)
            })
            .await
            .unwrap()
        };
        let mut echo = accept().await;
        for expected in [
            Message::Text("hello".into()),
            Message::Binary(vec![0, 255, 73].into()),
        ] {
            let frame = echo.next().await.unwrap().unwrap();
            assert_eq!(frame, expected);
            echo.send(frame).await.unwrap();
        }
        assert!(matches!(echo.next().await, Some(Ok(Message::Close(_)))));
        drop(echo);
        drop(accept().await);
        let mut interrupted = accept().await;
        cancel_ready.send(()).unwrap();
        let disconnect = timeout(Duration::from_secs(5), interrupted.next())
            .await
            .unwrap();
        assert!(matches!(
            disconnect,
            None | Some(Err(_)) | Some(Ok(Message::Close(_)))
        ));
    });
    let directory = tempfile::tempdir().unwrap();
    let workspace = DevelopmentWorkspace::create(directory.path()).unwrap();
    let host = make_host(workspace, &origin, f.package_a.path());
    host.invoke(
        invocation("capabilities", "ws-caps", json!({}), "generic"),
        None,
        None,
        control(),
        None,
    )
    .await
    .unwrap();
    let reference = host
        .catalog()
        .unwrap()
        .into_iter()
        .find(|row| row.reference.operation_id == "local.six/async")
        .unwrap()
        .reference;
    let probe = json!({"schemaVersion":2,"kind":"connectivity","configuration":{"endpointBaseUrl":origin,"credentialRef":"stable-credential"}});

    let restricted_directory = tempfile::tempdir().unwrap();
    let restricted_workspace = DevelopmentWorkspace::create(restricted_directory.path()).unwrap();
    let restricted = make_host(restricted_workspace, &origin, f.package_b.path());
    restricted
        .invoke(
            invocation("capabilities", "ws-caps-denied", json!({}), "generic"),
            None,
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    let restricted_reference = restricted
        .catalog()
        .unwrap()
        .into_iter()
        .find(|row| row.reference.operation_id == "local.six/async")
        .unwrap()
        .reference;
    let denied = restricted
        .invoke(
            invocation("probe", "ws-feature-denied", probe.clone(), "video"),
            Some(restricted_reference),
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(data(&denied.response)["connection"], "not_checked");
    restricted.wait_idle().await.unwrap();

    for request in ["ws-roundtrip", "ws-disconnect"] {
        let receipt = host
            .invoke(
                invocation("probe", request, probe.clone(), "video"),
                Some(reference.clone()),
                None,
                control(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(data(&receipt.response)["connection"], "ready");
    }
    let lifetime = control();
    let mut probe_task = {
        let host = host.clone();
        let lifetime = lifetime.clone();
        tokio::spawn(async move {
            host.invoke(
                invocation("probe", "ws-cancel", probe, "video"),
                Some(reference),
                None,
                lifetime,
                None,
            )
            .await
        })
    };
    tokio::select! {
        ready = timeout(Duration::from_secs(20), cancel_started) => ready.unwrap().unwrap(),
        early = &mut probe_task => match early.unwrap() {
            Ok(receipt) => panic!("WebSocket invocation finished before reaching the server: {:?}", receipt.response),
            Err(error) => panic!("WebSocket invocation failed before reaching the server: {error}"),
        },
    }
    lifetime.cancel();
    let cancelled = timeout(Duration::from_secs(10), probe_task)
        .await
        .unwrap()
        .unwrap();
    match cancelled {
        Ok(receipt) => assert!(receipt.cancellation.is_some()),
        Err(error) => assert_eq!(error.code, "CANCELLED"),
    }
    host.wait_idle().await.unwrap();
    server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operation_preflight_runs_through_worker_without_network_or_media_side_effects() {
    let f = fixture();
    let (origin, calls, server) = server().await;
    let directory = tempfile::tempdir().unwrap();
    let workspace = DevelopmentWorkspace::create(directory.path()).unwrap();
    let host = make_host(workspace, &origin, f.package_a.path());
    host.invoke(
        invocation("capabilities", "preflight-caps", json!({}), "generic"),
        None,
        None,
        control(),
        None,
    )
    .await
    .unwrap();
    let reference = host
        .catalog()
        .unwrap()
        .into_iter()
        .find(|v| v.reference.operation_id == "local.six/async")
        .unwrap()
        .reference;
    let configuration = json!({"endpointBaseUrl":origin,"credentialRef":"stable-credential"});
    host.invoke(
        invocation(
            "probe",
            "preflight-connect",
            json!({"schemaVersion":2,"kind":"connectivity","configuration":configuration}),
            "video",
        ),
        Some(reference.clone()),
        None,
        control(),
        None,
    )
    .await
    .unwrap();
    let before = calls.lock().unwrap().clone();
    let request = json!({"schemaVersion":2,"kind":"operation_preflight","environmentReady":true,
        "modelId":reference.model_id,"capabilityKey":reference.capability_key,"operationId":reference.operation_id,
        "operationVersion":reference.operation_version,"inputSchemaDigest":reference.input_schema_digest,
        "requestDigest":"a".repeat(64),"configuration":configuration,"input":{"prompt":"preflight","strength":0.5},"mediaMetadata":[]});
    let result = host
        .invoke(
            invocation("probe", "operation-preflight", request, "video"),
            Some(reference),
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(data(&result.response)["status"], "ready");
    assert_eq!(*calls.lock().unwrap(), before);
    host.wait_idle().await.unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn generic_preflight_freezes_input_and_material_before_any_submit() {
    use bgx_adapter_v2_validator::operation_input::{request_digest, seal_result};

    let f = fixture();
    let (origin, calls, server) = server().await;
    let directory = tempfile::tempdir().unwrap();
    let workspace = DevelopmentWorkspace::create(directory.path()).unwrap();
    let host = make_host(workspace.clone(), &origin, f.package_a.path());
    host.invoke(
        invocation("capabilities", "generic-caps", json!({}), "generic"),
        None,
        None,
        control(),
        None,
    )
    .await
    .unwrap();
    let selected = host
        .catalog()
        .unwrap()
        .into_iter()
        .find(|entry| entry.reference.operation_id == "local.six/prepared")
        .unwrap()
        .reference;
    let mut payload = submit(&selected, &origin);
    payload["input"]["strength"] = json!(0.375);
    let mut prepare = json!({
        "schemaVersion":2,"kind":"operation_input_preflight","selection":selected,
        "configuration":payload["configuration"],"environment":{"revisionDigest":"e".repeat(64),"ready":true},
        "input":payload["input"],"mediaMetadata":[]
    });
    prepare["requestDigest"] = json!(request_digest(&prepare).unwrap());
    let result = host
        .invoke(
            invocation("probe", "generic-prepare", prepare.clone(), "generic"),
            Some(selected.clone()),
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    let ready = data(&result.response);
    assert_eq!(ready["material"]["observed"], payload["input"]);
    assert!(calls.lock().unwrap().is_empty());
    let preparation = seal_result(&prepare, &ready).unwrap().unwrap();
    payload["environmentRevisionDigest"] = prepare["environment"]["revisionDigest"].clone();
    host.wait_idle().await.unwrap();
    drop(host);

    let host = make_host(workspace, &origin, f.package_a.path());
    host.invoke(
        invocation("capabilities", "generic-caps-reopen", json!({}), "generic"),
        None,
        None,
        control(),
        None,
    )
    .await
    .unwrap();
    for (name, invalid) in [
        ("missing", payload.clone()),
        ("stale-input", {
            let mut value = payload.clone();
            value["preparation"] = preparation.clone();
            value["input"]["strength"] = json!(0.5);
            value
        }),
        ("stale-material", {
            let mut value = payload.clone();
            value["preparation"] = preparation.clone();
            value["preparation"]["material"]["effectiveSeed"] = json!("0");
            value
        }),
        ("stale-environment", {
            let mut value = payload.clone();
            value["preparation"] = preparation.clone();
            value["environmentRevisionDigest"] = json!("f".repeat(64));
            value
        }),
    ] {
        let error = host
            .invoke(
                invocation("submit", name, invalid, "generic"),
                Some(selected.clone()),
                None,
                control(),
                None,
            )
            .await
            .err()
            .expect("stale preparation");
        assert_eq!(error.code, "PREPARATION_STALE");
    }
    assert!(calls.lock().unwrap().is_empty());

    payload["preparation"] = preparation;
    let response = host
        .invoke(
            invocation("submit", "generic-submit", payload, "generic"),
            Some(selected),
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(data(&response.response)["kind"], "completed");
    assert_eq!(
        *calls.lock().unwrap(),
        BTreeMap::from([("/submit".into(), 1)])
    );
    host.wait_idle().await.unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_submit_reply_resolves_through_real_probe_worker_without_another_submit() {
    #[derive(Default)]
    struct ContractAudit(Mutex<Vec<Value>>);
    impl bgx_adapter_v2_reference_host::before_send::BeforeSendSink for ContractAudit {
        fn persist<'a>(
            &'a self,
            record: &'a Value,
        ) -> bgx_adapter_v2_reference_host::before_send::PersistFuture<'a> {
            Box::pin(async move {
                bgx_adapter_v2_validator::SchemaRegistry::validate_public("host-channel-v1", record)
                    .map_err(|_|serde_json::from_value(json!({"code":"INVALID_INPUT","message":"Audit schema rejected before-send record"})).unwrap())?;
                self.0.lock().unwrap().push(record.clone());
                Ok(())
            })
        }
    }
    let audit = Arc::new(ContractAudit::default());
    let f = fixture();
    let resolution_package = tempfile::tempdir().unwrap();
    let artifact = fs::read(f.package_a.path().join("adapter.wasm")).unwrap();
    fs::write(resolution_package.path().join("adapter.wasm"), &artifact).unwrap();
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(f.package_a.path().join("manifest.json")).unwrap())
            .unwrap();
    manifest["requiredFeatures"]
        .as_array_mut()
        .unwrap()
        .push(json!("submission-resolution-v1"));
    let bytes = serde_json::to_vec(&manifest).unwrap();
    fs::write(resolution_package.path().join("manifest.json"), &bytes).unwrap();
    fs::write(
        resolution_package.path().join("manifest.sha256"),
        format!(
            "{} adapter.wasm\n{} manifest.json\n",
            hash_bytes(&artifact),
            hash_bytes(&bytes)
        ),
    )
    .unwrap();
    let (origin, calls, server) = server_with_auth(false).await;
    let make_local = |workspace: DevelopmentWorkspace, logical: &str, physical: Option<&str>| {
        let package = LoadedPackage::load(resolution_package.path(), &fixture_trust()).unwrap();
        let binding = Binding::new(
            "binding".into(),
            package.verified(),
            1,
            json!({"endpointBaseUrl":logical,"credentialRef":"none"}),
        )
        .unwrap();
        let mut config = config(workspace, logical, f);
        config.credentials.clear();
        if let Some(physical) = physical {
            config.network.origins.push(physical.into());
        }
        ReferenceHost::new(config, package, binding)
            .unwrap()
            .with_before_send(audit.clone())
    };
    let directory = tempfile::tempdir().unwrap();
    let workspace = DevelopmentWorkspace::create(directory.path()).unwrap();
    let host = make_local(workspace.clone(), &origin, None);
    host.invoke(
        invocation("capabilities", "resolution-caps", json!({}), "generic"),
        None,
        None,
        control(),
        None,
    )
    .await
    .unwrap();
    let reference = host
        .catalog()
        .unwrap()
        .into_iter()
        .find(|v| v.reference.operation_id == "local.six/async")
        .unwrap()
        .reference;
    let mut input = submit(&reference, &origin);
    input["input"]["prompt"] = json!("lose-response");
    input["configuration"]["credentialRef"] = json!("none");
    // Two cold worker compilations (identity + submit) share this one deadline.
    let failure = host
        .invoke(
            invocation("submit", "lost-original", input, "video"),
            Some(reference.clone()),
            None,
            Control::new(Some(Instant::now() + Duration::from_secs(90))),
            None,
        )
        .await;
    assert!(failure
        .as_ref()
        .map_or(true, |receipt| serde_json::to_value(&receipt.response)
            .unwrap()
            .get("error")
            .is_some()));
    if let Err(error) = &failure {
        eprintln!("lost reply error: {error:?}");
    }
    if calls.lock().unwrap().get("/submit").is_none() {
        for entry in fs::read_dir(workspace.root().join("traces")).unwrap() {
            eprintln!(
                "dispatch trace {}",
                fs::read_to_string(entry.unwrap().path()).unwrap()
            );
        }
    }
    assert_eq!(
        calls.lock().unwrap().get("/submit"),
        Some(&1),
        "The fixture must actually accept the original POST before testing recovery"
    );
    host.wait_idle().await.unwrap();
    drop(host);
    let store = CheckpointStore::open(
        &workspace,
        SnapshotPolicy::new(vec![KEY.as_bytes().to_vec().into()]).unwrap(),
    )
    .unwrap();
    let checkpoint = store
        .read("lost-original", "lost-original")
        .unwrap()
        .unwrap();
    assert_eq!(checkpoint["state"], "acceptance_unknown");
    assert_eq!(
        checkpoint["submissionScope"]["storeId"],
        "fixture-durable-store"
    );
    let frozen_bytes = || -> Vec<u8> {
        rusqlite::Connection::open_with_flags(
            workspace.root().join("checkpoint-fixtures.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap()
        .query_row(
            "SELECT frozen FROM checkpoint_fixture WHERE request_id='lost-original'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    let frozen_before = frozen_bytes();
    drop(store);
    // A separately verified package can observe the original remote task under
    // review without opening a checkpoint session or gaining a submit permit.
    let imported = bgx_adapter_v2_reference_host::imported_query::ImportedQuery {
        original_checkpoint: checkpoint.clone(),
        original_frozen: serde_json::from_slice(&frozen_before).unwrap(),
        original_account_id: "original-account".into(),
        current_account_id: "original-account".into(),
        review: serde_json::from_value(json!({
            "schemaVersion":1,"authority":"operatorReviewed","reviewedBy":"fixture-reviewer",
            "originalRequestId":"lost-original","originalRequestDigest":checkpoint["requestDigest"],
            "accountId":"original-account","vendorTaskId":"real-job-one","resumeToken":null,
            "evidence":[{"reference":"fixture-billing-receipt","sha256":hash_bytes(b"original remote acceptance")}]
        })).unwrap(),
    };
    let make_review_host = || {
        let package = LoadedPackage::load(f.package_b.path(), &fixture_trust()).unwrap();
        assert_ne!(
            serde_json::to_value(package.verified().identity()).unwrap(),
            checkpoint["package"]
        );
        let binding = Binding::new(
            "binding".into(),
            package.verified(),
            1,
            json!({"endpointBaseUrl":origin,"credentialRef":"none"}),
        )
        .unwrap();
        ReferenceHost::new(config(workspace.clone(), &origin, f), package, binding).unwrap()
    };
    let mut wrong_account = imported.clone();
    wrong_account.current_account_id = "other-account".into();
    assert!(make_review_host()
        .with_imported_query(wrong_account)
        .is_err());
    let review_host = make_review_host().with_imported_query(imported).unwrap();
    review_host
        .invoke(
            invocation("capabilities", "review-caps", json!({}), "generic"),
            None,
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    let review_reference = review_host
        .catalog()
        .unwrap()
        .into_iter()
        .find(|c| c.reference.operation_id == "local.six/async")
        .unwrap()
        .reference;
    let mut reviewed_task = task(&review_reference, &origin);
    reviewed_task["configuration"]["credentialRef"] = json!("none");
    let mut wrong_task = reviewed_task.clone();
    wrong_task["vendorTaskId"] = json!("not-the-reviewed-vendor-id");
    for (op, req, payload, root) in [
        ("query", "wrong-vendor", wrong_task, "lost-original"),
        (
            "query",
            "wrong-original",
            reviewed_task.clone(),
            "different-original",
        ),
        (
            "cancel",
            "forbidden-cancel",
            reviewed_task.clone(),
            "lost-original",
        ),
        (
            "submit",
            "forbidden-submit",
            submit(&review_reference, &origin),
            "lost-original",
        ),
    ] {
        let result = review_host
            .invoke(
                invocation(op, req, payload, "video"),
                None,
                Some(root.into()),
                control(),
                None,
            )
            .await;
        assert_eq!(result.err().unwrap().code, "PERMISSION_DENIED", "{req}");
    }
    assert_eq!(
        *calls.lock().unwrap(),
        BTreeMap::from([("/submit".into(), 1)])
    );
    let receipt = review_host
        .invoke(
            invocation("query", "review-original", reviewed_task, "video"),
            None,
            Some("lost-original".into()),
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(data(&receipt.response)["status"], "succeeded");
    review_host.wait_idle().await.unwrap();
    drop(review_host);
    assert_eq!(calls.lock().unwrap().get("/query"), Some(&1));
    let store = CheckpointStore::open(&workspace, SnapshotPolicy::new(vec![]).unwrap()).unwrap();
    assert_eq!(
        store
            .read("lost-original", "lost-original")
            .unwrap()
            .unwrap(),
        checkpoint
    );
    assert_eq!(frozen_bytes(), frozen_before);
    drop(store);
    server.abort();
    server.await.unwrap_err();
    let (physical, resumed_calls, second_server) = server_with_auth(false).await;
    assert_ne!(origin, physical);
    let route = |checkpoint: &Value| {
        serde_json::from_value::<bgx_adapter_v2_reference_host::managed_route::ManagedRecoveryRoute>(json!({
        "schemaVersion":1,"package":checkpoint["package"],"bindingId":checkpoint["bindingId"],
        "requestId":checkpoint["requestId"],"requestDigest":checkpoint["requestDigest"],"expectedRevision":checkpoint["revision"],
        "submissionScope":checkpoint["submissionScope"],"logicalOrigin":origin,"physicalOrigin":physical,
        "configurationOriginPointer":"/endpointBaseUrl",
        "physicalInstanceId":"restarted-owned-process","expiresAtUnixMs":
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64+120_000})).unwrap()
    };
    let resumed = make_local(workspace.clone(), &origin, Some(&physical))
        .with_managed_recovery_route(route(&checkpoint));
    let request = json!({"schemaVersion":2,"kind":"submission_resolution","requestId":"lost-original",
        "requestDigest":checkpoint["requestDigest"],"expectedRevision":checkpoint["revision"],"package":checkpoint["package"],
        "bindingId":checkpoint["bindingId"],"configuration":{"endpointBaseUrl":origin,"credentialRef":"none"},
        "submissionScope":checkpoint["submissionScope"]});
    let mut wrong_store = route(&checkpoint);
    wrong_store.submission_scope["storeId"] = json!("replacement-store");
    let rejected = make_local(workspace.clone(), &origin, Some(&physical))
        .with_managed_recovery_route(wrong_store);
    assert!(rejected
        .invoke(
            invocation(
                "probe",
                "reject-replacement-store",
                request.clone(),
                "video"
            ),
            None,
            Some("lost-original".into()),
            control(),
            None
        )
        .await
        .is_err());
    rejected.wait_idle().await.unwrap();
    assert!(resumed_calls.lock().unwrap().is_empty());
    assert!(resumed
        .invoke(
            invocation(
                "submit",
                "forbidden-new-submit",
                submit(&reference, &origin),
                "video"
            ),
            Some(reference.clone()),
            None,
            control(),
            None
        )
        .await
        .is_err());
    assert!(resumed_calls.lock().unwrap().is_empty());
    let resolved = resumed
        .invoke(
            invocation("probe", "resolve-original", request, "video"),
            None,
            Some("lost-original".into()),
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(data(&resolved.response)["status"], "accepted");
    resumed.wait_idle().await.unwrap();
    let store = CheckpointStore::open(&workspace, SnapshotPolicy::new(vec![]).unwrap()).unwrap();
    let accepted = store
        .read("lost-original", "lost-original")
        .unwrap()
        .unwrap();
    assert_eq!(
        accepted["configurationDigest"],
        checkpoint["configurationDigest"]
    );
    assert_eq!(accepted["requestDigest"], checkpoint["requestDigest"]);
    assert_eq!(accepted["submissionScope"], checkpoint["submissionScope"]);
    drop(store);
    let resumed = make_local(workspace.clone(), &origin, Some(&physical))
        .with_managed_recovery_route(route(&accepted));
    let mut task_request = task(&reference, &origin);
    task_request["configuration"]["credentialRef"] = json!("none");
    let queried = resumed
        .invoke(
            invocation("query", "query-resolved", task_request, "video"),
            None,
            Some("lost-original".into()),
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(data(&queried.response)["status"], "succeeded");
    assert_eq!(
        data(&queried.response)["usage"],
        json!({"measurements":[{
            "metric":"local.six/third_party_consume_money","unit":"local.six/currency","amount":"13.2","source":"reported"
        }]})
    );
    assert_eq!(calls.lock().unwrap().get("/submit"), Some(&1));
    assert_eq!(resumed_calls.lock().unwrap().get("/resolve"), Some(&1));
    assert_eq!(resumed_calls.lock().unwrap().get("/query"), Some(&1));
    assert_eq!(resumed_calls.lock().unwrap().get("/submit"), None);
    assert_eq!(frozen_bytes(), frozen_before);
    let records = audit.0.lock().unwrap();
    assert_eq!(
        records.len(),
        3,
        "one original submit, resolution and query, each persisted before actual HTTP"
    );
    assert!(records
        .iter()
        .all(|r| r["url"].as_str().unwrap().starts_with(&origin)));
    drop(records);
    resumed.wait_idle().await.unwrap();
    second_server.abort();
}
#[derive(Default)]
struct Sink(Mutex<Vec<Value>>);
impl EventSink for Sink {
    fn consume<'a>(
        &'a self,
        event: &'a bgx_adapter_v2_ports::wire::StreamEventV1,
    ) -> EventFuture<'a> {
        Box::pin(async move {
            self.0
                .lock()
                .unwrap()
                .push(serde_json::to_value(event).unwrap());
            Ok(())
        })
    }
}
async fn server() -> (
    String,
    Arc<Mutex<BTreeMap<String, usize>>>,
    tokio::task::JoinHandle<()>,
) {
    server_with_auth(true).await
}
async fn server_with_auth(
    require_auth: bool,
) -> (
    String,
    Arc<Mutex<BTreeMap<String, usize>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(Mutex::new(BTreeMap::new()));
    let observed = calls.clone();
    let run = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let calls = observed.clone();
            tokio::spawn(async move {
                let mut header = vec![];
                loop {
                    let byte = stream.read_u8().await.unwrap();
                    header.push(byte);
                    if header.ends_with(b"\r\n\r\n") {
                        break;
                    }
                    assert!(header.len() < 32768);
                }
                let text = String::from_utf8(header).unwrap();
                let path = text
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .to_owned();
                if require_auth {
                    assert!(text
                        .to_ascii_lowercase()
                        .contains(&format!("authorization: bearer {KEY}")));
                } else {
                    assert!(!text.to_ascii_lowercase().contains("authorization:"));
                }
                let length = text
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .and_then(|s| s.parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                assert!(length < 1048576);
                let mut body = vec![0; length];
                stream.read_exact(&mut body).await.unwrap();
                if path == "/upload" {
                    assert!(body.starts_with(b"\x89PNG"));
                }
                *calls.lock().unwrap().entry(path).or_default() += 1;
                let body = json!({"ok":true,"job":"real-job-one"}).to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            });
        }
    });
    (origin, calls, run)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn six_operations_sync_async_generic_and_second_adapter_run_through_real_worker() {
    let f = fixture();
    let (origin, calls, server) = server().await;
    let directory = tempfile::tempdir().unwrap();
    let workspace = DevelopmentWorkspace::create(directory.path()).unwrap();
    let host = make_host(workspace.clone(), &origin, f.package_a.path());
    host.invoke(
        invocation("capabilities", "caps", json!({}), "generic"),
        None,
        None,
        control(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(host.catalog().unwrap().len(), 4);
    host.invoke(
        invocation("capabilities", "caps-refresh", json!({}), "generic"),
        None,
        None,
        control(),
        None,
    )
    .await
    .unwrap();
    let refs = host.catalog().unwrap();
    let synchronous = refs
        .iter()
        .find(|v| v.reference.operation_id == "local.six/sync")
        .unwrap()
        .reference
        .clone();
    let asynchronous = refs
        .iter()
        .find(|v| v.reference.operation_id == "local.six/async")
        .unwrap()
        .reference
        .clone();
    let generic = refs
        .iter()
        .find(|v| v.reference.operation_id == "local.six/classify")
        .unwrap()
        .reference
        .clone();
    let package_probe = host
        .invoke(
            invocation(
                "probe",
                "package-probe",
                json!({"schemaVersion":2,"kind":"package_validation","configuration":{}}),
                "generic",
            ),
            None,
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(data(&package_probe.response)["connection"], "not_checked");
    assert!(calls.lock().unwrap().is_empty());
    host.invoke(invocation("probe","connect",json!({"schemaVersion":2,"kind":"connectivity","configuration":{"endpointBaseUrl":origin,"credentialRef":"stable-credential"}}),"video"),Some(asynchronous.clone()),None,control(),None).await.unwrap();
    let image = workspace.root().join("source.png");
    image::RgbImage::from_pixel(2, 3, image::Rgb([10u8, 20, 30]))
        .save(&image)
        .unwrap();
    let lease = host
        .import_media("upload", "source", &image, "image", control())
        .await
        .unwrap();
    let input_media = json!({"id":"source","kind":"image","handle":lease.handle,"mime":lease.stat.r#mime,"fileName":lease.file_name,"byteLength":lease.stat.r#byte_length});
    let upload=host.invoke(invocation("upload","upload",json!({"schemaVersion":2,"modelId":asynchronous.model_id,"capabilityKey":asynchronous.capability_key,"operationId":asynchronous.operation_id,"operationVersion":asynchronous.operation_version,"role":"source","media":input_media,"configuration":{"endpointBaseUrl":origin,"credentialRef":"stable-credential"}}),"video"),Some(asynchronous.clone()),None,control(),None).await.unwrap();
    assert_eq!(data(&upload.response)["uploadRef"], "uploaded-source");
    let sink = Arc::new(Sink::default());
    let sync = host
        .invoke(
            invocation("submit", "sync", submit(&synchronous, &origin), "video"),
            Some(synchronous.clone()),
            None,
            control(),
            Some(sink.clone()),
        )
        .await
        .unwrap();
    assert!(sync.worker_pid.unwrap() > 0);
    let output = data(&sync.response);
    assert_eq!(output["outputs"][0]["media"]["byteLength"], "3");
    assert!(workspace
        .root()
        .join("objects")
        .join(output["outputs"][0]["media"]["fileName"].as_str().unwrap())
        .is_file());
    assert_eq!(sink.0.lock().unwrap().len(), 1);
    let generic_result = host
        .invoke(
            invocation("submit", "generic", submit(&generic, &origin), "generic"),
            Some(generic.clone()),
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        data(&generic_result.response)["data"]["description"],
        "adapter-a"
    );
    let changed = workspace.root().join("changed-source.png");
    image::RgbImage::from_pixel(2, 3, image::Rgb([90u8, 80, 70]))
        .save(&changed)
        .unwrap();
    let bad_lease = host
        .import_media(
            "bad-upload-reference",
            "source",
            &changed,
            "image",
            control(),
        )
        .await
        .unwrap();
    let mut wrong = submit(&asynchronous, &origin);
    wrong["media"] = json!([{"id":"source","kind":"image","handle":bad_lease.handle,"mime":bad_lease.stat.r#mime,"fileName":bad_lease.file_name,"byteLength":bad_lease.stat.r#byte_length}]);
    wrong["input"]["source"] = json!({"mediaId":"source"});
    wrong["uploads"] = json!([{"mediaId":"source","uploadRef":"uploaded-source"}]);
    assert!(host
        .invoke(
            invocation("submit", "bad-upload-reference", wrong, "video"),
            Some(asynchronous.clone()),
            None,
            control(),
            None
        )
        .await
        .is_err());
    assert_eq!(calls.lock().unwrap().get("/submit"), Some(&2));
    let lease = host
        .import_media("async", "source", &image, "image", control())
        .await
        .unwrap();
    let mut async_input = submit(&asynchronous, &origin);
    async_input["media"] = json!([{"id":"source","kind":"image","handle":lease.handle,"mime":lease.stat.r#mime,"fileName":lease.file_name,"byteLength":lease.stat.r#byte_length}]);
    async_input["input"]["source"] = json!({"mediaId":"source"});
    async_input["uploads"] = json!([{"mediaId":"source","uploadRef":"uploaded-source"}]);
    let accepted = host
        .invoke(
            invocation("submit", "async", async_input, "video"),
            Some(asynchronous.clone()),
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(data(&accepted.response)["vendorTaskId"], "real-job-one");
    host.wait_idle().await.unwrap();
    drop(host);
    // Fresh host and credentials, no capability discovery, no old media handle.
    let resumed = make_host(workspace.clone(), &origin, f.package_a.path());
    let store = CheckpointStore::open(
        &workspace,
        SnapshotPolicy::new(vec![KEY.as_bytes().to_vec().into()]).unwrap(),
    )
    .unwrap();
    let sync_checkpoint = store.read("sync", "sync").unwrap().unwrap();
    let accepted_checkpoint = store.read("async", "async").unwrap().unwrap();
    drop(store);
    let frozen: Vec<u8> =
        rusqlite::Connection::open(workspace.root().join("checkpoint-fixtures.sqlite"))
            .unwrap()
            .query_row(
                "SELECT frozen FROM checkpoint_fixture WHERE request_id='async'",
                [],
                |row| row.get(0),
            )
            .unwrap();
    let accepted_query = bgx_adapter_v2_reference_host::imported_query::ImportedQuery {
        original_checkpoint: accepted_checkpoint.clone(),
        original_frozen: serde_json::from_slice(&frozen).unwrap(),
        original_account_id: "original-account".into(),
        current_account_id: "original-account".into(),
        review: serde_json::from_value(json!({
            "schemaVersion":1,"authority":"acceptedCheckpoint","reviewedBy":"fixture",
            "originalRequestId":"async","originalRequestDigest":accepted_checkpoint["requestDigest"],
            "accountId":"original-account","vendorTaskId":accepted_checkpoint["vendorTaskId"],
            "resumeToken":accepted_checkpoint["resumeToken"],
            "evidence":[{"reference":"original-inventory","sha256":accepted_checkpoint["package"]["digest"]}]
        })).unwrap(),
    };
    let archived_dir = tempfile::tempdir().unwrap();
    let archive_host = |name| {
        let root = archived_dir.path().join(name);
        fs::create_dir(&root).unwrap();
        make_host(
            DevelopmentWorkspace::create(&root).unwrap(),
            &origin,
            f.package_a.path(),
        )
    };
    let mut wrong_task = accepted_query.clone();
    wrong_task.review.vendor_task_id = "different-remote-task".into();
    assert!(archive_host("wrong-task")
        .with_imported_query(wrong_task)
        .is_err());
    let wrong_package = make_host(workspace.clone(), &origin, f.package_b.path());
    assert!(wrong_package
        .with_imported_query(accepted_query.clone())
        .is_err());
    assert!(archive_host("accepted")
        .with_imported_query(accepted_query)
        .is_ok());
    assert_eq!(
        sync_checkpoint["mediaIdentities"].as_array().unwrap().len(),
        1
    );
    let identity = serde_json::from_value(sync_checkpoint["mediaIdentities"][0].clone()).unwrap();
    let mut recovery_media =
        MediaBroker::new(workspace.clone(), Duration::from_secs(60), None).unwrap();
    let recovered = recovery_media
        .rehydrate(&resumed.scope("recovered-output"), &identity, &control())
        .unwrap();
    assert_ne!(
        sync_checkpoint["result"]["outputs"][0]["media"]["handle"],
        recovered.handle
    );
    assert_eq!(
        recovery_media
            .read(
                &resumed.scope("recovered-output"),
                &recovered.handle,
                0,
                10,
                &control()
            )
            .unwrap(),
        [165, 0, 1]
    );
    recovery_media.close().unwrap();
    let cancelled = resumed
        .invoke(
            invocation("cancel", "cancel", task(&asynchronous, &origin), "video"),
            None,
            Some("async".into()),
            control(),
            None,
        )
        .await
        .unwrap();
    assert!(cancelled.cancellation.unwrap().query_required());
    let queried = resumed
        .invoke(
            invocation("query", "query", task(&asynchronous, &origin), "video"),
            None,
            Some("async".into()),
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(data(&queried.response)["status"], "succeeded");
    assert_eq!(
        data(&queried.response)["usage"],
        json!({"measurements":[{
            "metric":"local.six/third_party_consume_money","unit":"local.six/currency","amount":"13.2","source":"reported"
        }]})
    );
    resumed.wait_idle().await.unwrap();
    let store = CheckpointStore::open(
        &workspace,
        SnapshotPolicy::new(vec![KEY.as_bytes().to_vec().into()]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        store.read("async", "async").unwrap().unwrap()["state"],
        "terminal"
    );
    drop(store);
    let other_dir = tempfile::tempdir().unwrap();
    let other_ws = DevelopmentWorkspace::create(other_dir.path()).unwrap();
    let other = make_host(other_ws, &origin, f.package_b.path());
    other
        .invoke(
            invocation("capabilities", "b-caps", json!({}), "generic"),
            None,
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    let reference = other
        .catalog()
        .unwrap()
        .into_iter()
        .find(|v| v.reference.operation_id == "local.six/classify")
        .unwrap()
        .reference;
    let receipt = other
        .invoke(
            invocation("submit", "b-submit", submit(&reference, &origin), "generic"),
            Some(reference),
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(data(&receipt.response)["data"]["description"], "adapter-b");
    other.wait_idle().await.unwrap();
    assert_eq!(calls.lock().unwrap().get("/submit"), Some(&4));
    assert_eq!(calls.lock().unwrap().get("/query"), Some(&1));
    assert_eq!(calls.lock().unwrap().get("/cancel"), Some(&1));
    let mut denied_http = false;
    for entry in fs::read_dir(workspace.root().join("traces")).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.windows(KEY.len()).any(|b| b == KEY.as_bytes()));
        for line in std::str::from_utf8(&bytes).unwrap().lines() {
            let event: Value = serde_json::from_str(line).unwrap();
            if event["stage"] == "managed_port" && event["code"] == "PERMISSION_DENIED" {
                assert_eq!(event["port"], "host-http.execute");
                assert_eq!(event["httpMethod"], "GET");
                assert_eq!(event["reason"], "http_permission_denied");
                assert!(event["requestId"].is_string());
                assert!(event.get("url").is_none());
                assert!(event.get("message").is_none());
                denied_http = true;
            }
        }
    }
    assert!(
        denied_http,
        "Denied HTTP must remain diagnosable even when the guest handles it"
    );
    server.abort();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_input_and_missing_features_never_contact_remote_and_missing_consumer_fails() {
    let f = fixture();
    let (origin, calls, server) = server().await;
    let directory = tempfile::tempdir().unwrap();
    let workspace = DevelopmentWorkspace::create(directory.path()).unwrap();
    let host = make_host(workspace.clone(), &origin, f.package_a.path());
    host.invoke(
        invocation("capabilities", "caps", json!({}), "generic"),
        None,
        None,
        control(),
        None,
    )
    .await
    .unwrap();
    let reference = host
        .catalog()
        .unwrap()
        .into_iter()
        .find(|v| v.reference.operation_id == "local.six/sync")
        .unwrap()
        .reference;
    let mut payload = submit(&reference, &origin);
    payload["input"]["strength"] = json!(2);
    assert!(host
        .invoke(
            invocation("submit", "bad-input", payload, "video"),
            Some(reference.clone()),
            None,
            control(),
            None
        )
        .await
        .is_err());
    let mut request = serde_json::to_value(invocation(
        "submit",
        "missing-feature",
        submit(&reference, &origin),
        "video",
    ))
    .unwrap();
    request["enabledFeatures"] = json!([]);
    assert!(host
        .invoke(
            serde_json::from_value(request).unwrap(),
            Some(reference.clone()),
            None,
            control(),
            None
        )
        .await
        .is_err());
    assert!(calls.lock().unwrap().is_empty());
    let result = timeout(
        Duration::from_secs(30),
        host.invoke(
            invocation(
                "submit",
                "no-consumer",
                submit(&reference, &origin),
                "video",
            ),
            Some(reference),
            None,
            control(),
            None,
        ),
    )
    .await
    .unwrap();
    assert!(result.is_err());
    host.wait_idle().await.unwrap();
    assert_eq!(calls.lock().unwrap().get("/submit"), Some(&1));
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discovery_can_render_a_first_configuration_without_network_privileges() {
    let f = fixture();
    let (origin, calls, server) = server().await;
    let directory = tempfile::tempdir().unwrap();
    let workspace = DevelopmentWorkspace::create(directory.path()).unwrap();
    let package = LoadedPackage::load(f.package_a.path(), &fixture_trust()).unwrap();
    let binding = Binding::new("binding".into(), package.verified(), 1, json!({})).unwrap();
    let host = ReferenceHost::new(config(workspace, &origin, f), package, binding).unwrap();
    let receipt = host
        .invoke(
            invocation("capabilities", "unconfigured", json!({}), "generic"),
            None,
            None,
            control(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        data(&receipt.response)["capabilityContracts"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let views = host.catalog().unwrap();
    for v in &views {
        assert!(v.supported);
        assert!(!v.environment_ready);
        assert_eq!(v.readiness["issues"][0]["code"], "INVALID_CONFIGURATION");
    }
    assert!(host
        .invoke(
            invocation(
                "probe",
                "invalid-config-probe",
                json!({"schemaVersion":2,"kind":"connectivity","configuration":{}}),
                "generic"
            ),
            Some(views[0].reference.clone()),
            None,
            control(),
            None
        )
        .await
        .is_err());
    assert!(calls.lock().unwrap().is_empty());
    host.wait_idle().await.unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropped_import_uses_request_cleanup_and_wait_idle_without_affecting_another_request() {
    let f = fixture();
    let (origin, _, server) = server().await;
    let directory = tempfile::tempdir().unwrap();
    let workspace = DevelopmentWorkspace::create(directory.path()).unwrap();
    let host = make_host(workspace.clone(), &origin, f.package_a.path());
    let path = workspace.root().join("large.bin");
    let mut file = fs::File::create(&path).unwrap();
    let block = vec![0xa5; 1048576];
    for _ in 0..64 {
        std::io::Write::write_all(&mut file, &block).unwrap();
    }
    drop(file);
    let result = timeout(
        Duration::from_millis(1),
        host.import_media("dropped-import", "large", &path, "file", Control::new(None)),
    )
    .await;
    assert!(result.is_err());
    timeout(Duration::from_secs(10), host.wait_idle())
        .await
        .unwrap()
        .unwrap();
    for session in fs::read_dir(workspace.root().join("staging")).unwrap() {
        assert_eq!(fs::read_dir(session.unwrap().path()).unwrap().count(), 0);
    }
    let small = workspace.root().join("small.bin");
    fs::write(&small, [0xa5, 0, 1]).unwrap();
    let lease = host
        .import_media("another-request", "small", &small, "file", control())
        .await
        .unwrap();
    assert_eq!(lease.stat.r#byte_length, "3");
    assert!(path.is_file());
    server.abort();
}
