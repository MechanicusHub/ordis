# folio-chat 实现契约

## 1. 效力

本文档是实现期唯一行为契约，`blueprint.md` 是需求来源，两者冲突时以本文档为准。行为变更先改本文档，再改代码。每个机制只在本文档定义一次，`README.md` 只描述使用方式，不重述机制。

## 2. 运行形态

服务端是单个 Rust 可执行文件，默认监听 `127.0.0.1:8080`。用户通过普通 HTML 表单提交问题，页面不含 JavaScript、Cookie、localStorage，不使用数据库。每个 Session 的历史保存在一个 Markdown 文件里。AI 调用使用 OpenAI 兼容的 `/chat/completions` 接口，DeepSeek 与 OpenRouter 只通过配置切换。

## 3. 工具链与依赖

构建使用机器上现有的 Rust stable 工具链 `x86_64-unknown-linux-gnu`，产物依赖系统 glibc。不安装 target，不做静态链接，不引入交叉编译工具链。

直接依赖固定为以下 9 个 crate，首次构建由 cargo 从 crates.io 拉取到 `CARGO_HOME` 缓存，不安装系统软件。

| crate | 版本 | features | 用途 |
|---|---|---|---|
| `tiny_http` | 0.12 | 默认 | HTTP 1.1 服务端，同步阻塞 |
| `ureq` | 2.12 | `json` | HTTPS 客户端，rustls |
| `serde` | 1 | `derive` | 配置与 API 结构 |
| `serde_json` | 1 | 默认 | API JSON 序列化 |
| `toml` | 1 | 默认 | 配置解析 |
| `pulldown-cmark` | 0.13 | 默认 | 助手回答转 HTML |
| `percent-encoding` | 2 | 默认 | 表单解码 |
| `getrandom` | 0.3 | 默认 | Session ID 随机字节 |
| `time` | 0.3 | `formatting` | RFC 3339 时间戳 |

## 4. 目录结构

```text
folio-chat/
├── Cargo.toml
├── Cargo.lock
├── config.example.toml
├── README.md
├── scripts/live-check.sh
├── src/
│   ├── lib.rs
│   ├── main.rs
│   ├── config.rs
│   ├── session.rs
│   ├── chat.rs
│   └── web.rs
└── tests/e2e.rs
```

- `src/lib.rs` 导出 `config`、`session`、`chat`、`web` 四个模块，供集成测试直接构造服务端。
- `src/main.rs` 解析命令行参数，加载配置，绑定监听，把每个请求交给 `web`。
- `src/config.rs` 定义配置结构、路径推导、校验。
- `src/session.rs` 负责 Session ID 生成与校验、Markdown 文件读写、每会话互斥锁、原子写入。
- `src/chat.rs` 负责把历史转成 API 消息、发起请求、解析回答。
- `src/web.rs` 负责路由、表单解码、HTML 页面生成、Markdown 渲染、错误页。

## 5. 配置

### 5.1 路径与优先级

配置文件路径按顺序取第一个存在的来源：`--config PATH`，环境变量 `FOLIO_CHAT_CONFIG`，`${XDG_CONFIG_HOME}/folio-chat/config.toml`。`XDG_CONFIG_HOME` 未设置时用 `$HOME/.config`。文件不存在、不是普通文件或 TOML 解析失败时，向 stderr 打印路径和错误原因，退出码 2。

### 5.2 键

| 键 | 类型 | 默认 | 说明 |
|---|---|---|---|
| `listen` | string | `127.0.0.1:8080` | 监听地址，必须能解析为 socket 地址 |
| `data_dir` | string | `${XDG_DATA_HOME}/folio-chat/sessions` | 必须是绝对路径，`~` 不做展开 |
| `active_provider` | string | 无，必填 | 取值 `deepseek` 或 `openrouter` |
| `deepseek.base_url` | string | `https://api.deepseek.com` | 接口根地址 |
| `deepseek.model` | string | 无 | 生效时必填 |
| `deepseek.api_key` | string | 无 | 生效时必填 |
| `openrouter.base_url` | string | `https://openrouter.ai/api/v1` | 接口根地址 |
| `openrouter.model` | string | 无 | 生效时必填 |
| `openrouter.api_key` | string | 无 | 生效时必填 |
| `chat.timeout_secs` | integer | `120` | 单次 API 请求超时，取值 1 到 600 |
| `chat.max_message_bytes` | integer | `32768` | 单条用户消息字节上限，取值 1 到 1048576 |
| `chat.system_prompt` | string | 无 | 省略时不发送 system 消息，出现时作为 messages 第一条 |

`XDG_DATA_HOME` 未设置时，默认数据目录为 `$HOME/.local/share/folio-chat/sessions`。

### 5.3 校验

- `active_provider` 不是 `deepseek` 或 `openrouter` 时退出码 2。
- 生效 provider 对应的 `api_key` 与 `model` 必须非空，未生效 provider 的段落可以整体省略。
- `base_url` 必须是 `https`；仅当主机为 `127.0.0.1`、`localhost` 或 `[::1]` 时允许 `http`，用于本地 mock。
- `api_key`、`model`、`base_url` 不得包含控制字符与空白字符，避免破坏请求头与会话文件结构。
- `data_dir` 不是绝对路径时退出码 2；目录不存在时在启动阶段创建，创建失败退出码 2。
- 所有配置错误都在 stderr 指明具体键名和期望取值。

### 5.4 监听覆盖

`--listen ADDR` 覆盖配置中的 `listen`，其他键仍从配置文件读取。命令行不提供 provider 切换参数。

## 6. Session 识别

- Session ID 是 16 字节系统随机数的小写十六进制表示，共 32 个字符。
- `GET /` 每次生成一个新的 Session ID，创建对应文件后返回 `303`，`Location: /chat/<id>`。
- 后续请求从 URL 路径取 Session ID，格式校验只接受 32 个小写十六进制字符；其他形式一律 `404`，不进入文件系统。
- 文件路径固定为 `data_dir` 与 `<id>.md` 拼接，不读取用户提供的任何路径片段。
- 不使用 Cookie、localStorage、查询参数或请求头识别会话。

## 7. Markdown 文件格式

每个 Session 一个文件，命名 `<session_id>.md`，内容形如：

````markdown
# folio-chat session

- session: 3f9a1c2b7d4e50618293a4b5c6d7e8f9
- created: 2026-11-24T10:00:00Z
- provider: deepseek
- model: deepseek-chat

<!-- folio turn: user -->
`````
问题原文
`````
<!-- folio turn: assistant -->
`````
回答原文
`````
````

格式规则：

- 文件头之后按轮次排列，每条消息由一行角色头和紧接的一个围栏代码块组成。角色头只有两种：`<!-- folio turn: user -->` 与 `<!-- folio turn: assistant -->`。
- 围栏由反引号组成，长度等于该条消息内容中最长连续反引号数量加 3，最少 3 个。围栏长度因此大于内容中任何反引号连续段，内容无法提前闭合围栏。
- 内容原样写入，不做转义或改写。内容中的角色头样式文本位于围栏内，解析器只在围栏外识别角色头。
- 写入形态固定为：围栏行，内容，换行，闭合围栏行。读取时取两个围栏行之间的全部文本并去掉末尾一个换行，内容首尾的换行和空行因此原样保留。
- 解析按换行切分，匹配围栏行与角色头行前去掉行尾 `\r`，内容行保留原字节。
- 文件头的 `provider` 与 `model` 在每次成功写入时更新为当前生效配置；`created` 只在创建时写入。
- 文件头中无法识别的行忽略，围栏外的非角色行忽略。
- 文件结构无法解析时按损坏处理，返回 `500` 页面并保留原文件不覆盖。

## 8. 写入与并发

- 每个 Session 对应一把互斥锁，锁表由全局 `Mutex` 保护的 `HashMap` 维护，键为 Session ID，值为该会话锁的共享句柄，进程内生效。
- `POST` 处理期间持有该 Session 的锁，覆盖读取历史、调用 API、写回文件三个阶段。不同 Session 的处理可以并行。
- 写入方式为：在 `data_dir` 内写临时文件 `<id>.md.tmp`，`sync_all` 后 `rename` 覆盖目标，再对目录执行 fsync。进程异常退出不会留下半截文件。
- API 调用失败时不写入任何内容，用户消息不落盘，页面保留用户输入供重试。

## 9. 路由

| 方法与路径 | 行为 |
|---|---|
| `GET /` | 新建 Session，返回 `303` 到 `/chat/<id>` |
| `GET /sessions` | 返回会话列表页 |
| `GET /chat/<id>` | 返回该会话页面；ID 非法或文件不存在返回 `404` 页面 |
| `POST /chat/<id>` | 解码表单并完成一轮对话，成功后返回 `303` 到 `/chat/<id>#bottom` |
| 其他路径 | `404` 页面 |
| 其他方法 | `405` 页面，带 `Allow` 响应头 |

`POST` 处理顺序：

1. 校验 Session ID 与文件存在性，不通过返回 `404`。
2. 读取 `Content-Type`，要求 `application/x-www-form-urlencoded`，否则 `415`。
3. 读取请求体，超过 `max_message_bytes` 返回 `413`。
4. 解码 `message` 字段，`+` 转为空格，百分号序列按 UTF-8 解码，解码失败返回 `400`。
5. 去掉消息首尾空白后为空时，返回 `200` 页面并保留表单内容，不调用 API。
6. 获取会话锁，读取历史，追加用户消息后请求 API。
7. API 成功且内容非空时，一次写入用户消息与助手消息，返回 `303`。
8. API 失败时返回 `502` 页面，正文包含 provider、HTTP 状态码、截断到 800 字符的错误信息，表单保留刚输入的文字。

## 10. AI 调用

- 请求地址为 `<base_url>/chat/completions`，方法 `POST`，请求头为 `Authorization: Bearer <api_key>` 与 `Content-Type: application/json`。
- 请求体为 `{"model": "<model>", "messages": [{"role": "user|assistant|system", "content": "..."}]}`。存在 `chat.system_prompt` 时，system 消息放在最前，随后是全部历史与本次用户消息。
- 读取 `choices[0].message.content`，必须是字符串且非空，否则按失败处理。
- 超时取 `chat.timeout_secs`。网络错误、非 2xx、JSON 解析失败、内容为空都归为 API 失败，映射为 `502`。
- `api_key` 只出现在发往 provider 的请求头中。页面、错误信息、日志都不输出 key，日志中的 Authorization 固定为 `Bearer ***`。

## 11. 页面

- 响应头固定为 `Content-Type: text/html; charset=utf-8`、`Cache-Control: no-store`、`Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; form-action 'self'`。
- 页面结构：会话 ID 与当前 provider、model 的页头，页头带"会话列表"链接；按时间顺序排列的消息区；提交表单；页尾锚点 `id="bottom"`。
- 用户消息放在 `<article class="user">` 内，全部 HTML 转义后输出，左侧竖线、等宽字体、`white-space: pre-wrap`；助手消息放在 `<article class="assistant">` 内，普通正文样式。两种消息不使用"你""助手"等文字标签，只靠结构与字体区分。
- 助手消息用 pulldown-cmark 渲染，启用表格、删除线、任务列表。原始 HTML 事件一律转义成文本输出。
- 链接只允许 `http:`、`https:`、`mailto:` 与 `#` 开头，其他协议降级为纯文本。
- 表单为 `<form method="post" action="/chat/<id>"><textarea name="message" rows="1"></textarea><input type="submit" value="发送"></form>`，单行输入，无 placeholder，不保留上次草稿，无任何脚本。
- 会话列表页按文件最后修改时间倒序排列，每行显示最后更新时间、provider 与 model、消息条数、首条用户消息前 40 个字符，整行链接到 `/chat/<id>`；无法解析的文件单独显示为"无法读取"且不带链接；空目录显示"还没有会话"；页头带"新会话"链接指向 `/`。
- 样式内联在单个 `<style>` 标签，包含窄栏宽度、等宽字体、`prefers-color-scheme` 深浅色。
- 页面文案用中文，代码与注释用英文。

## 12. 错误处理

| 场景 | 响应 |
|---|---|
| 配置错误 | stderr 说明键名与期望，退出码 2 |
| 未知路径 | `404` 页面，包含返回首页的链接 |
| Session ID 非法或文件不存在 | `404` 页面 |
| 方法不支持 | `405` 页面与 `Allow` |
| Content-Type 不符 | `415` 页面 |
| 请求体超限 | `413` 页面 |
| 表单解码失败 | `400` 页面 |
| 会话文件损坏或读写失败 | `500` 页面，不覆盖原文件 |
| API 失败 | `502` 页面，包含 provider、状态码、错误摘要与重试表单 |

错误页均为完整 HTML，包含同一套样式与返回链接。

## 13. 测试

`cargo test` 全程离线，不调用真实 provider。

单元测试：

- Session ID 校验：32 个小写十六进制通过；31 与 33 个字符、大写、含 `../`、含百分号编码、空串拒绝。
- Markdown 往返：正文含三反引号、伪角色头、CRLF、空行、中文、超长反引号串、首尾空行时逐字节还原。
- 元数据解析：未知行忽略，缺字段时行为确定。
- 配置：默认路径推导、优先级、校验失败场景、允许 `http` 仅限本机主机。
- 渲染：原始 HTML 被转义，`javascript:` 链接降级为文本，正常 Markdown 结构输出预期标签。

集成测试 `tests/e2e.rs` 在进程内启动一个记录请求的 mock provider，用 ureq 作为客户端：

1. `GET /` 返回 `303` 与合法 Location，跟随得到 `200` 页面。
2. `POST` 消息后返回 `303`，页面包含 mock 回答，文件出现两条消息。
3. 同 Session 再发一条，mock 收到的 messages 等于历史加新问题。
4. 另一 Session 的 messages 不包含前一会话内容。
5. 用同一 `data_dir` 新建服务端实例，旧 URL 能读到历史。
6. 用 openrouter 配置启动，mock 收到的路径、model、Authorization 与 base_url 正确。
7. 同 Session 并发两个 POST，文件中两轮内容完整。
8. mock 返回 500 时页面为 `502`，文件字节未变，页面不含 api_key。
9. 会话列表按最后修改时间倒序，空目录与损坏文件分别显示提示与无链接条目，页头链接指向 `/` 与 `/sessions`。

## 14. 验收

交付前实际执行：

1. `cargo build --release`
2. `cargo test`
3. 在 `target/check` 下生成临时配置与数据目录，启动 release 二进制，检查首页 `303`、页面渲染、`/sessions` 列表、`404`、`405`、API 失败页。
4. 用 `cha -d <url>` 渲染首页与会话页，确认文本浏览器可读。
5. `cargo clippy` 仅在组件已存在时运行，缺失则跳过并说明。

`scripts/live-check.sh BASE_URL [DATA_DIR]` 供用户配置真实 key 后自测：取首页 `303` 的 Location 得到 Session ID，提交一条固定问题，断言返回 `303` 且会话页包含回答，最后打印 `data_dir` 下对应 Markdown 文件路径，数据目录非默认时由第二个参数传入。脚本不读取、不打印 api_key。

## 15. 执行约束

- 代码注释、文档注释、配置示例注释一律英文并使用英文标点。用户可见文案用中文。
- 文件内容用 `write` 与 `edit` 工具产生，不用 `sed`、`awk` 或 shell 重定向改写文件。
- 不安装任何软件、组件、target 或工具链，不修改系统配置、环境变量、PATH 与全局 git 配置。
- git 仓库使用局部身份 `deepseek <deepseek@localhost>`，按模块提交，提交信息英文，每个 commit 在提交前可编译。
- 交付代码不含 TODO、占位实现与隐式默认值；缺失配置项直接报错。
- 实现范围以本文档为准，超出范围的改动先改本文档。

## 16. 不做

- 不做自主规划、Agent、多 Agent、MCP、插件、工具编排。
- 不做用户注册、多用户、权限体系。
- 不做任务队列、后台调度、流式输出。
- 不做前端 JavaScript、SPA、前端构建工具。
- 不做数据库、Redis 或任何外部状态服务。
- 不做会话删除、重命名、导出。
- 不做联网搜索与网页阅读。
- 不做 Docker、Kubernetes、Nginx、systemd 安装或部署脚本。
