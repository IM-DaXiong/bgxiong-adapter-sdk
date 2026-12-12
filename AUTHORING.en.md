
## Operation preflight source implementation (unreleased)

New image and video operations use [Operation Input v1](profiles/operation-input-v1/README.en.md). The package declares the full input, runs the metadata-only preparation, and maps the frozen values into platform requests. The current application release uses the existing operation contracts until its coordinated upgrade.

Authors can declare conformance case `C37` with transcripts from the same package. Record a ready preparation, a submit that consumes it, and a rejection with a field pointer. `conform` replays the transcripts and checks the operation identity, input, configuration, environment revision, and preparation digest before it marks this case `ACTUALLY_EXECUTED`.

Declare `websocket-v1` when an operation needs `host-websocket`. Open uses the authorized HTTP origin corresponding to its `ws` or `wss` URL. The handles belong to the current invocation. Read and write carry text or binary messages, and a finite read wait can return `idle` while the connection stays open. Close the handle when finished. Metadata-only preparation cannot open it.

When `jwt-host-time-v1` is negotiated, a `jwt-hs256` signing specification can include `hostTime` with `lifetimeSeconds` and `notBeforeLeewaySeconds`. Omit `iss`, `nbf`, and `exp` from `claimsJson`. The host fills them using the authorized credential's public ID and UTC clock. Send the resulting authorization only to the origin granted to that credential.

With `derived-hmac-credential-v1` and an `hmac-sha256-credential` grant, call `credential-utc-seconds` for the current Unix time as a decimal string. Format the request date and canonical bytes as the platform requires. The `hmac-sha256-credential` signing specification accepts a `derivation` object containing the ordered `messages` and `authorizationTemplate`. The template accepts `{publicId}`, `{date}`, and the required `{hexHmacOfCanonical}`. Only the signed authorization leaves the host, and the HTTP broker accepts it only at the credential's authorized origin.

The isolated video-speech work adds a metadata-only `probe` kind, `operation_preflight`. Require `operation-preflight-v1` and, for driving-audio video, `video-speech-v1`. Select a discovered operation using the same model/operation/schema identity as submit, provide its schema-valid input and frozen configuration, and provide media summaries only. The runtime permits diagnostic logging only; unknown service/model readiness must be blocked. No uploads, generation or checkpoint writes are authorized. See [video-speech profile](profiles/video-speech-v1/README.en.md). This source increment is uncompiled and untested; generated types and public SDK release are pending.

## Dynamic operation choices

Declare `operation-form-options-v1` in the manifest's required features and add `uiSchema.dynamicOptions` entries like `{"fieldPointer":"/palette","enabledBy":"/colorize"}`. Each target identifies an editable string control in this operation. The optional condition identifies an editable boolean switch. The host sends a `probe` with `kind="operation_form_options"`, schema version 2, model ID, capability key, operation ID and version, input schema digest, and the bound configuration. Return the same kind and exactly one field per declaration. A field has ordered unique string `choices`. If unavailable, send an empty array and a short user-facing `reason`. Values must satisfy the declared field schema. This probe permits diagnostic logs and bodyless HTTP GET with a buffered response up to 4 MiB, within existing binding/network permissions. Validate the final selection again on submit. The [palette example](examples/form-options/src/lib.rs) is an executable offline fixture.

## Text thinking settings

Declare configurable thinking mode and depth per `text.generate` operation using its existing `inputSchema` and `uiSchema.controls`. The `displayRole` lets hosts group related settings. The `fieldPointer` identifies the field actually submitted to the operation. Hosts show declared controls and submit schema-valid selections. The package owns their mapping to the provider API.

- `displayRole: "thinkingMode"` identifies the mode. Use a boolean `toggle`, such as `/parameters/thinking`, for on and off. Use an enum-backed `select` for multiple modes. Include only supported values, such as `off`, `on`, and `auto`. Use `auto` only when the provider supports adaptive thinking.
- `displayRole: "thinkingEffort"` identifies depth. Use an ordered string enum and a `select`, such as `/parameters/effort`. List levels from least to most effort. The lowest level still permits thinking. Use the mode to turn thinking off. An operation with adjustable depth and no mode choice declares only the depth control.

Declare each role at most once per operation. A field's `default` must be a valid value and represent the adapter's behavior when that field is omitted. Allow omission when the provider determines a variable default. If depth is inapplicable when thinking is off, the host may retain the selection in the draft and omit it from that submission. Declare other restrictions between mode and depth in the operation schema and revalidate them in the package before sending the provider request.

## Dynamic model catalog (dynamic-model-catalog-v1)

Official and third-party text packages share one discovery entry. Declare `modelSource.kind=adapterProbe` and **do not** also declare static `modelIds`.

1. Host issues `probe` with `kind=model_catalog` using the selected binding configuration.
2. Map your author service (e.g. `GET /engines`) into the standard catalog response.
3. Host freezes a per-binding snapshot; `submit` must not perform another catalog HTTP call.
4. Example: `examples/dynamic-text-catalog`; mock server: `tests/mock_service.py`.

```
bgx-adapter-v2 build --sdk <SDK> --project examples/dynamic-text-catalog
bgx-adapter-v2 pack  --sdk <SDK> --project examples/dynamic-text-catalog --out <empty-dir>
```
