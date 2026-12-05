//! Fixture package for `video-speech-segments-v1` host receive联调.
//! Embedded JSON shapes are the contract samples; a full wasm guest can wrap them
//! the same way as `examples/sync-api` when packaging a live adapter process.
//! This crate validates the fixtures so the sample is more than empty scaffolding.

use serde_json::Value;

pub const FINAL_FIXTURE: &str = include_str!("../result.final.example.json");
pub const SEGMENTS_FIXTURE: &str = include_str!("../result.segments.example.json");

#[derive(Debug)]
pub struct FixtureError(&'static str);

pub fn parse_final() -> Result<Value, FixtureError> {
    serde_json::from_str(FINAL_FIXTURE).map_err(|_| FixtureError("final fixture JSON"))
}

pub fn parse_segments() -> Result<Value, FixtureError> {
    serde_json::from_str(SEGMENTS_FIXTURE).map_err(|_| FixtureError("segments fixture JSON"))
}

/// Ensure flat segments cover `0..sampleCount` without gaps/overlaps and unique media ids.
pub fn assert_segments_coverage(data: &Value) -> Result<(), FixtureError> {
    if data.get("kind").and_then(Value::as_str) != Some("segments") {
        return Err(FixtureError("kind must be segments"));
    }
    let sample_count = data
        .get("sampleCount")
        .and_then(Value::as_u64)
        .ok_or(FixtureError("sampleCount"))?;
    let segments = data
        .get("segments")
        .and_then(Value::as_array)
        .ok_or(FixtureError("segments"))?;
    let mut cursor = 0u64;
    let mut ids = std::collections::BTreeSet::new();
    let mut media = std::collections::BTreeSet::new();
    for segment in segments {
        let id = segment
            .get("id")
            .and_then(Value::as_str)
            .ok_or(FixtureError("segment.id"))?;
        if !ids.insert(id.to_owned()) {
            return Err(FixtureError("duplicate segment id"));
        }
        let start = segment
            .get("startSample")
            .and_then(Value::as_u64)
            .ok_or(FixtureError("startSample"))?;
        let end = segment
            .get("endSample")
            .and_then(Value::as_u64)
            .ok_or(FixtureError("endSample"))?;
        if start != cursor || end <= start {
            return Err(FixtureError("segment range"));
        }
        cursor = end;
        let media_id = segment
            .pointer("/video/mediaId")
            .and_then(Value::as_str)
            .ok_or(FixtureError("video.mediaId"))?;
        if !media.insert(media_id.to_owned()) {
            return Err(FixtureError("duplicate mediaId"));
        }
    }
    if cursor != sample_count {
        return Err(FixtureError("incomplete coverage"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_fixture_parses() {
        let value = parse_final().expect("final");
        assert_eq!(value["kind"], "final");
    }

    #[test]
    fn segments_fixture_covers_full_audio() {
        let value = parse_segments().expect("segments");
        assert_segments_coverage(&value).expect("coverage");
        assert_eq!(value["segments"].as_array().unwrap().len(), 2);
    }
}
