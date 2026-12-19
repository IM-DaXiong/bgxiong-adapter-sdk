//! Singing profile v1 cross-field input, descriptor, and result validation.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::{ContractError, ValidatedOperationInput};

fn is_safe_media_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('/') && !id.contains('\\') && !id.contains("..")
}

pub fn validate_input(context: &ValidatedOperationInput) -> Result<(), ContractError> {
    let op_id = context.operation()["id"].as_str().unwrap_or("");
    let input = &context.request()["input"];

    match op_id {
        "std/singing.convert" => validate_convert_input(input),
        "std/singing.relyrics" => validate_relyrics_input(input),
        "std/singing.align" => validate_align_input(input),
        _ => Ok(()),
    }
}

fn validate_voice_reference(vr: &Value) -> Result<(), ContractError> {
    if vr.is_null() {
        return Ok(());
    }
    match vr["mode"].as_str() {
        Some("localAudio") => {
            let audio = vr["audio"].as_str().unwrap_or("");
            if !is_safe_media_id(audio) {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    "/input/voiceReference/audio",
                    "localAudio voiceReference requires a valid media lease audio id",
                ));
            }
            if vr.get("voiceId").is_some() || vr.get("accountScope").is_some() {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    "/input/voiceReference",
                    "localAudio voiceReference must not include platformVoice fields",
                ));
            }
            Ok(())
        }
        Some("platformVoice") => {
            if vr["voiceId"].as_str().map(str::is_empty).unwrap_or(true)
                || vr["accountScope"]
                    .as_str()
                    .map(str::is_empty)
                    .unwrap_or(true)
            {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    "/input/voiceReference",
                    "platformVoice requires non-empty voiceId and accountScope",
                ));
            }
            if vr.get("audio").is_some() || vr.get("transcript").is_some() {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    "/input/voiceReference",
                    "platformVoice must not include localAudio fields",
                ));
            }
            Ok(())
        }
        Some("source") => {
            if vr.get("audio").is_some()
                || vr.get("voiceId").is_some()
                || vr.get("accountScope").is_some()
            {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    "/input/voiceReference",
                    "source voiceReference must not include localAudio or platformVoice fields",
                ));
            }
            Ok(())
        }
        _ => Err(ContractError::new(
            "INVALID_INPUT",
            "/input/voiceReference/mode",
            "unsupported voiceReference mode",
        )),
    }
}

fn validate_convert_input(input: &Value) -> Result<(), ContractError> {
    if let Some(src) = input["sourceAudio"].as_str() {
        if !is_safe_media_id(src) {
            return Err(ContractError::new(
                "INVALID_INPUT",
                "/input/sourceAudio",
                "sourceAudio must be a media lease identifier, not a filesystem path",
            ));
        }
    }
    validate_voice_reference(&input["voiceReference"])?;
    let policy = input["pitchPolicy"].as_str().unwrap_or("");
    let auto_shift = input["autoShift"].as_bool();
    let shift = input["pitchShiftSemitones"].as_i64();
    if policy == "preserve_original" {
        if auto_shift == Some(true) {
            return Err(ContractError::new(
                "INVALID_INPUT",
                "/input/autoShift",
                "preserve_original pitchPolicy forbids autoShift=true",
            ));
        }
        if shift.is_some_and(|s| s != 0) {
            return Err(ContractError::new(
                "INVALID_INPUT",
                "/input/pitchShiftSemitones",
                "preserve_original pitchPolicy requires pitchShiftSemitones=0 or omitted",
            ));
        }
    } else if policy == "manual_shift" && auto_shift == Some(true) {
        return Err(ContractError::new(
            "INVALID_INPUT",
            "/input/autoShift",
            "manual_shift pitchPolicy forbids autoShift=true",
        ));
    }
    if matches!(input["outputFormat"].as_str(), Some("wav" | "flac"))
        && input.get("bitrateKbps").is_some()
    {
        return Err(ContractError::new(
            "INVALID_INPUT",
            "/input/bitrateKbps",
            "lossless outputFormat must not send bitrateKbps",
        ));
    }
    Ok(())
}

fn validate_relyrics_input(input: &Value) -> Result<(), ContractError> {
    if let Some(src) = input["sourceAudio"].as_str() {
        if !is_safe_media_id(src) {
            return Err(ContractError::new(
                "INVALID_INPUT",
                "/input/sourceAudio",
                "sourceAudio must be a media lease identifier, not a filesystem path",
            ));
        }
    }
    validate_voice_reference(&input["voiceReference"])?;
    match input["mode"].as_str() {
        Some("fullSong") => {
            if input["newLyrics"]
                .as_str()
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
            {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    "/input/newLyrics",
                    "fullSong relyrics requires non-empty newLyrics",
                ));
            }
            if input.get("lines").is_some() {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    "/input/lines",
                    "fullSong relyrics must not fabricate lineTimed lines",
                ));
            }
            Ok(())
        }
        Some("lineTimed") => {
            if input["sampleRateHz"].as_u64().is_none() {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    "/input/sampleRateHz",
                    "lineTimed relyrics requires sampleRateHz",
                ));
            }
            let lines = input["lines"].as_array().ok_or_else(|| {
                ContractError::new(
                    "INVALID_INPUT",
                    "/input/lines",
                    "lineTimed relyrics requires non-empty lines",
                )
            })?;
            if lines.is_empty() {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    "/input/lines",
                    "lineTimed relyrics requires at least one line",
                ));
            }
            let mut seen_ids = BTreeSet::new();
            let mut prev_end: Option<u64> = None;
            for (idx, line) in lines.iter().enumerate() {
                let line_id = line["lineId"].as_str().unwrap_or("");
                if !seen_ids.insert(line_id.to_owned()) {
                    return Err(ContractError::new(
                        "INVALID_INPUT",
                        &format!("/input/lines/{idx}/lineId"),
                        "duplicate lineId in lineTimed relyrics",
                    ));
                }
                let start = line["startSample"].as_u64().unwrap_or(0);
                let end = line["endSample"].as_u64().unwrap_or(0);
                if start >= end {
                    return Err(ContractError::new(
                        "INVALID_INPUT",
                        &format!("/input/lines/{idx}/endSample"),
                        "line endSample must exceed startSample",
                    ));
                }
                if let Some(prev) = prev_end {
                    if start < prev {
                        return Err(ContractError::new(
                            "INVALID_INPUT",
                            &format!("/input/lines/{idx}/startSample"),
                            "lineTimed lines must be ordered and non-overlapping",
                        ));
                    }
                }
                prev_end = Some(end);
                if let Some(w_start) = line["windowStartSample"].as_u64() {
                    if w_start > start {
                        return Err(ContractError::new(
                            "INVALID_INPUT",
                            &format!("/input/lines/{idx}/windowStartSample"),
                            "windowStartSample must not exceed startSample",
                        ));
                    }
                }
                if let Some(w_end) = line["windowEndSample"].as_u64() {
                    if w_end < end {
                        return Err(ContractError::new(
                            "INVALID_INPUT",
                            &format!("/input/lines/{idx}/windowEndSample"),
                            "windowEndSample must not precede endSample",
                        ));
                    }
                }
            }
            Ok(())
        }
        _ => Err(ContractError::new(
            "INVALID_INPUT",
            "/input/mode",
            "unsupported relyrics mode",
        )),
    }
}

fn validate_align_input(input: &Value) -> Result<(), ContractError> {
    let lines = input["lines"].as_array().ok_or_else(|| {
        ContractError::new("INVALID_INPUT", "/input/lines", "align requires lines")
    })?;
    let mut seen_ids = BTreeSet::new();
    for (idx, line) in lines.iter().enumerate() {
        let line_id = line["lineId"].as_str().unwrap_or("");
        if !seen_ids.insert(line_id.to_owned()) {
            return Err(ContractError::new(
                "INVALID_INPUT",
                &format!("/input/lines/{idx}/lineId"),
                "duplicate lineId in align input",
            ));
        }
    }
    Ok(())
}

pub fn validate_descriptor(descriptor: &Value) -> Result<(), ContractError> {
    let pitch = &descriptor["pitchCapability"];
    if pitch["strictOriginalSupported"] == true && pitch["autoShiftDisableable"] == false {
        return Err(ContractError::new(
            "INVALID_PACKAGE",
            "/pitchCapability/strictOriginalSupported",
            "cannot declare strictOriginalSupported when autoShiftDisableable is false",
        ));
    }
    if let Some(range) = pitch.get("manualSemitoneRange").filter(|v| v.is_object()) {
        let min = range["min"].as_i64().unwrap_or(0);
        let max = range["max"].as_i64().unwrap_or(0);
        if min > max {
            return Err(ContractError::new(
                "INVALID_PACKAGE",
                "/pitchCapability/manualSemitoneRange",
                "manualSemitoneRange min must not exceed max",
            ));
        }
    }
    Ok(())
}

pub fn validate_result(operation: &Value, value: &Value) -> Result<(), ContractError> {
    let op_id = operation["id"].as_str().unwrap_or("");
    let is_terminal = value["kind"] == "completed" || value["status"] == "succeeded";
    if !is_terminal {
        return Ok(());
    }

    if op_id == "std/singing.align" {
        let aligned = value["data"]["alignedLines"].as_array().ok_or_else(|| {
            ContractError::new(
                "INVALID_INPUT",
                "/data/alignedLines",
                "align result requires alignedLines",
            )
        })?;
        let mut seen = BTreeSet::new();
        let mut prev_end: Option<u64> = None;
        for (idx, line) in aligned.iter().enumerate() {
            let line_id = line["lineId"].as_str().unwrap_or("");
            if !seen.insert(line_id.to_owned()) {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    &format!("/data/alignedLines/{idx}/lineId"),
                    "duplicate lineId in align output",
                ));
            }
            let start = line["startSample"].as_u64().unwrap_or(0);
            let end = line["endSample"].as_u64().unwrap_or(0);
            if start >= end {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    &format!("/data/alignedLines/{idx}/endSample"),
                    "aligned line endSample must exceed startSample",
                ));
            }
            if let Some(prev) = prev_end {
                if start < prev {
                    return Err(ContractError::new(
                        "INVALID_INPUT",
                        &format!("/data/alignedLines/{idx}/startSample"),
                        "aligned lines must be ordered and non-overlapping",
                    ));
                }
            }
            prev_end = Some(end);
        }
        return Ok(());
    }

    if !matches!(op_id, "std/singing.convert" | "std/singing.relyrics") {
        return Ok(());
    }

    let mut delivered_audio: BTreeMap<&str, &str> = BTreeMap::new();
    for output in value["outputs"].as_array().into_iter().flatten() {
        if output["kind"] == "media" && output["media"]["kind"] == "audio" {
            if let (Some(id), Some(role)) =
                (output["media"]["id"].as_str(), output["role"].as_str())
            {
                delivered_audio.insert(id, role);
            }
        }
    }

    let primary_id = value["data"]["primaryOutputId"].as_str().ok_or_else(|| {
        ContractError::new(
            "INVALID_INPUT",
            "/data/primaryOutputId",
            "singing result requires primaryOutputId",
        )
    })?;
    if !delivered_audio.contains_key(primary_id) {
        return Err(ContractError::new(
            "INVALID_INPUT",
            "/data/primaryOutputId",
            "primaryOutputId must identify a delivered audio lease",
        ));
    }

    let tracks = value["data"]["tracks"].as_array().ok_or_else(|| {
        ContractError::new(
            "INVALID_INPUT",
            "/data/tracks",
            "singing result requires non-empty tracks",
        )
    })?;
    let mut primary_is_preview = false;
    let mut has_vocals_track = false;
    for (idx, track) in tracks.iter().enumerate() {
        let out_id = track["outputId"].as_str().unwrap_or("");
        let Some(&slot_role) = delivered_audio.get(out_id) else {
            return Err(ContractError::new(
                "INVALID_INPUT",
                &format!("/data/tracks/{idx}/outputId"),
                "track outputId must identify a delivered audio lease",
            ));
        };
        let track_role = track["trackRole"].as_str().unwrap_or("");
        if out_id == primary_id && track_role == "preview" {
            primary_is_preview = true;
        }
        if track_role == "vocals" && slot_role == "vocals" {
            has_vocals_track = true;
        }
        if let Some(range) = track.get("rangeSamples").filter(|v| v.is_object()) {
            let start = range["startSample"].as_u64().unwrap_or(0);
            let end = range["endSample"].as_u64().unwrap_or(0);
            if start >= end {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    &format!("/data/tracks/{idx}/rangeSamples"),
                    "track rangeSamples endSample must exceed startSample",
                ));
            }
        }
    }

    if primary_is_preview {
        return Err(ContractError::new(
            "INVALID_INPUT",
            "/data/primaryOutputId",
            "preview track cannot masquerade as terminal primaryOutputId",
        ));
    }

    let requires_vocals = operation["outputSlots"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|slot| slot["role"] == "vocals" && slot["minCount"].as_u64().unwrap_or(0) >= 1);
    if requires_vocals && !has_vocals_track {
        return Err(ContractError::new(
            "INVALID_INPUT",
            "/data/tracks",
            "operation requires a delivered vocals track, cannot substitute fullMix or omit vocals",
        ));
    }

    Ok(())
}
