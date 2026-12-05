# Local video-speech-segments sample

Demonstrates a package that negotiates `video-speech-segments-v1` and may return either
`kind: "final"` or a flat `segments[]` covering `0..sampleCount`. This directory holds the
authoring contract fixtures; the host sample path under the app worktree stages these
JSON shapes through the real V2 receive path without calling remote H3/Wan GPUs.
