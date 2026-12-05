# video-speech-segments-v1

Optional overlay on `video-speech-v1` + `operation-preflight-v1`. One whole-audio submit may return:

- `kind: "final"` — single managed video + receipt (same shape as v1 payload fields)
- `kind: "segments"` — flat `segments[]` covering `0..sampleCount` without gaps/overlaps; unique segment ids and video media ids

No nested subsegments and no vendor continuation tokens in this profile. Legacy packages that only enable `video-speech-v1` keep the single-video hard rule.
