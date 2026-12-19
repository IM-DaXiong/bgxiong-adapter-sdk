//! Schema-generated native host ports shared by reference and production hosts.
mod generated;
pub use bgx_adapter_v2_sdk as wire;
pub use generated::*;

pub fn decimal_u64(value: &str) -> Result<u64, &'static str> {
    let parsed = value
        .parse::<u64>()
        .map_err(|_| "decimal value is outside u64")?;
    if parsed.to_string() != value {
        return Err("decimal value is not canonical");
    }
    Ok(parsed)
}

pub fn resource_policy() -> &'static serde_json::Value {
    static POLICY: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    POLICY.get_or_init(|| {
        serde_json::from_str(include_str!("../../../protocol/schema-policy.json"))
            .expect("published policy")
    })
}

pub struct Transfer {
    pub frame: wire::WorkerEnvelopeV2,
    pub chunk: Option<Vec<u8>>,
}

fn invalid() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "invalid worker media frame",
    )
}

impl Transfer {
    pub fn control(self) -> std::io::Result<wire::WorkerEnvelopeV2> {
        if self.chunk.is_some() {
            return Err(invalid());
        }
        Ok(self.frame)
    }
}

pub fn read_frame<R: std::io::Read>(
    reader: &mut R,
) -> std::io::Result<Option<wire::WorkerEnvelopeV2>> {
    read_transfer(reader)?.map(Transfer::control).transpose()
}

// The outer frame is unchanged. NUL cannot start a JSON document. A binary
// frame holds NUL, u32 LE header length, a typed control frame and one chunk.
pub fn read_transfer<R: std::io::Read>(reader: &mut R) -> std::io::Result<Option<Transfer>> {
    let mut header = [0u8; core::mem::size_of::<u32>()];
    let mut offset = 0;
    while offset < header.len() {
        match reader.read(&mut header[offset..]) {
            Ok(0) if offset == 0 => return Ok(None),
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "truncated worker frame header",
                ))
            }
            Ok(count) => offset += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    let length = u32::from_le_bytes(header) as usize;
    if length == 0
        || length as u64
            > resource_policy()["limits"]["maxFrameBytes"]
                .as_u64()
                .unwrap()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "worker frame exceeds public resource budget",
        ));
    }
    let mut payload = vec![0u8; length];
    reader.read_exact(&mut payload)?;
    let (head, chunk) = if payload[0] == 0 {
        let n =
            u32::from_le_bytes(payload.get(1..5).ok_or_else(invalid)?.try_into().unwrap()) as usize;
        let end = n.checked_add(5).ok_or_else(invalid)?;
        let bytes = payload.get(end..).ok_or_else(invalid)?;
        check_chunk(bytes)?;
        (&payload[5..end], Some(bytes.to_vec()))
    } else {
        (payload.as_slice(), None)
    };
    let frame = serde_json::from_slice(head).map_err(|_| invalid())?;
    if chunk.is_some() {
        check_slot(&frame)?;
    }
    Ok(Some(Transfer { frame, chunk }))
}

fn check_chunk(bytes: &[u8]) -> std::io::Result<()> {
    if bytes.len() as u64
        > resource_policy()["limits"]["maxMediaChunkBytes"]
            .as_u64()
            .unwrap()
    {
        return Err(invalid());
    }
    Ok(())
}

fn check_slot(frame: &wire::WorkerEnvelopeV2) -> std::io::Result<()> {
    let v = serde_json::to_value(frame).map_err(|_| invalid())?;
    let slot = match v["kind"].as_str() {
        Some("port_call") if v["call"]["method"] == "host-media.write" => {
            &v["call"]["args"]["bytes"]
        }
        Some("port_result") => &v["result"]["ok"],
        _ => return Err(invalid()),
    };
    if !slot.as_array().is_some_and(Vec::is_empty) {
        return Err(invalid());
    }
    Ok(())
}

pub fn write_transfer<W: std::io::Write>(
    writer: &mut W,
    frame: &wire::WorkerEnvelopeV2,
    chunk: Option<&[u8]>,
) -> std::io::Result<()> {
    let Some(chunk) = chunk else {
        return write_frame(writer, frame);
    };
    check_chunk(chunk)?;
    check_slot(frame)?;
    let head = serde_json::to_vec(frame).map_err(|_| invalid())?;
    let length = u32::try_from(5 + head.len() + chunk.len()).map_err(|_| invalid())?;
    if u64::from(length)
        > resource_policy()["limits"]["maxFrameBytes"]
            .as_u64()
            .unwrap()
    {
        return Err(invalid());
    }
    writer.write_all(&length.to_le_bytes())?;
    writer.write_all(&[0])?;
    writer.write_all(&(head.len() as u32).to_le_bytes())?;
    writer.write_all(&head)?;
    writer.write_all(chunk)?;
    writer.flush()
}

pub fn write_frame<W: std::io::Write>(
    writer: &mut W,
    frame: &bgx_adapter_v2_sdk::WorkerEnvelopeV2,
) -> std::io::Result<()> {
    let payload = serde_json::to_vec(frame).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid worker frame")
    })?;
    let length = u32::try_from(payload.len()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "worker frame length overflow",
        )
    })?;
    if payload.len() as u64
        > resource_policy()["limits"]["maxFrameBytes"]
            .as_u64()
            .unwrap()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "worker frame exceeds public resource budget",
        ));
    }
    writer.write_all(&length.to_le_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

#[cfg(test)]
mod media_tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn media_chunk_is_raw_and_bound_to_a_single_control_frame() {
        let frame = serde_json::from_value(json!({"schemaVersion":2,"kind":"port_call",
            "requestId":"sample","callId":"1","call":{"method":"host-media.write",
            "args":{"handle":"opaque","bytes":[]}}}))
        .unwrap();
        for bytes in [vec![], (0..=255).cycle().take(262144).collect::<Vec<u8>>()] {
            let mut wire = Vec::new();
            write_transfer(&mut wire, &frame, Some(&bytes)).unwrap();
            assert!(wire.ends_with(&bytes));
            assert_eq!(
                wire.len(),
                9 + serde_json::to_vec(&frame).unwrap().len() + bytes.len()
            );
            assert!(read_frame(&mut Cursor::new(&wire)).is_err());
            let decoded = read_transfer(&mut Cursor::new(&wire)).unwrap().unwrap();
            assert_eq!(decoded.chunk.unwrap(), bytes);
            assert_eq!(decoded.frame, frame);
            assert!(read_transfer(&mut Cursor::new(&wire[..wire.len() - 1])).is_err());
            wire[5..9].fill(255);
            assert!(read_transfer(&mut Cursor::new(&wire)).is_err());
        }
        let too_big = resource_policy()["limits"]["maxMediaChunkBytes"]
            .as_u64()
            .unwrap() as usize
            + 1;
        assert!(write_transfer(&mut Vec::new(), &frame, Some(&vec![1; too_big])).is_err());
    }

    #[test]
    fn only_empty_media_slots_accept_an_attachment() {
        for value in [
            json!({"schemaVersion":2,"kind":"cancel","requestId":"sample"}),
            json!({"schemaVersion":2,"kind":"port_result","requestId":"sample","callId":"1","result":{"ok":[0]}}),
            json!({"schemaVersion":2,"kind":"port_call","requestId":"sample","callId":"1",
                "call":{"method":"host-media.write","args":{"handle":"opaque","bytes":[0]}}}),
        ] {
            let frame = serde_json::from_value(value).unwrap();
            assert!(write_transfer(&mut Vec::new(), &frame, Some(&[255])).is_err());
        }
    }
}
