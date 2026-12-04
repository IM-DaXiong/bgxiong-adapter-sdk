# text-tools-v1

同步文本操作可以在其输入 schema 的 properties.agentTurn 中内联本目录的 agent-turn.schema.json。调用方逐模型、逐操作读取声明，使用和普通文本相同的模型、包版本、配置及凭证。现有 V2 submit、标准输出的 data 扩展和操作 schema 足以承载该配置。适配包的两种输入分别验证；agentTurn 自带消息历史，普通文本请求仍按自己的 schema 接收 messages。

agentTurn 使用固定的 profile、action 和 turnJson 三个字段。turnJson 是 JSON 对象的序列化字符串，承载随工具而变的参数 schema 与消息内容。作者先用 decode_turn 读取本次请求。宿主在 turnJson 中给出 system、按顺序排列的 messages、可用 tools 和可选的正整数 maxTokens。工具定义有 name、description 和 input_schema；调用使用 tool_use 块的 id、name 和 input；后续消息的 tool_result.tool_use_id 必须原样引用调用。用户附件和工具结果图片使用 image 块。Anthropic 风格的思考块及其签名随原消息回传，OpenAI 风格的思考历史使用 assistant 消息的 reasoning_content。

prepare 仅生成实际将发送的请求体，将最终序列化的 UTF-8 JSON 字符串放入完成结果的 data.requestBody。measure 走同一编码路径，返回精确的 UTF-8 字节数 data.requestBytes 和该字节序列的小写十六进制 SHA-256 data.requestSha256。宿主可用这两项核对超出 IPC 单帧大小的最终请求。图片和视频都可通过 URL 或本次会话的媒体租约传送。嵌套图片可引用本次提交的媒体租约，例如 {"type":"image","source":{"type":"media","mediaId":"input-image-1"}}。作者用 resolve_media 遍历消息和工具结果中的图片和视频，在模型的大小限制内读取租约。宿主应在禁用网络和凭证的环境下执行准备。invoke 使用相同的模型默认值、提示、工具列表及序列化方式，发送一次请求，将规范化后的原生答复序列化为字符串放入 data.agentTurnJson。标准 usage 另按 SDK 计量协议填报。错误按现有 SDK 错误字段传递；调用 ID、并行调用次序、输出截断和厂商用量必须保留。宿主持有工具清单、执行权限和结果回传逻辑。厂商消息里的普通文字只作为文字处理。

Rust 作者使用 text_tools::request(Wire::Anthropic 或 Wire::OpenAi, model, turn) 构造工具请求。包可以补充模型必填的默认输出上限等协议选项。prepare 与 invoke 必须走同一构造、序列化入口。text_tools::reply 把厂商原生答复投影成 content、stop_reason、usage 和可选 reasoning_content。没有原生工具能力的模型继续使用普通文本操作。安装端无需增加厂牌或模型白名单。
