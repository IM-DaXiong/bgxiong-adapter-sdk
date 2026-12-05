# video-speech-segments-v1

可选叠加 profile：在既有 `video-speech-v1` + `operation-preflight-v1` 基线上，允许包一次提交整条驱动音频后返回：

- `kind: "final"` — 与单视频完成等价（`video.mediaId` + receipt）
- `kind: "segments"` — 一层扁平 `segments[]`，按 `startSample`/`endSample` 覆盖 `0..sampleCount`，无重叠、无断档；每段唯一 `id` 与唯一视频 `mediaId`

不包含二层嵌套子段，也不发明厂商续办令牌。固定原声区间单段重放仍是独立可选能力，本 profile 只规范一次提交的回传形态。

旧包仅声明 `video-speech-v1` 时保持单视频硬校验不变。
