# folio-chat

一个用 Rust 写的、不用 JavaScript 的个人 AI Chat Web 服务.

浏览器只做两件事: 读页面、提交 HTML 表单. 服务端负责调用 AI、维护会话、把历史写进 Markdown 文件、生成 HTML. 没有数据库、没有 Cookie、没有 localStorage、没有前端构建工具.

## 功能

- 普通 HTML 表单提交问题, 文本浏览器同样可用.
- 同一会话连续提问, 服务端把完整历史发给模型.
- 每个会话一个 Markdown 文件, 直接用文本编辑器可读可改.
- 会话列表页按最近使用时间倒序, 点一下切换历史会话.
- 会话列表每行带删除按钮, 删除前有确认页.
- 会话由 URL 中的 Session ID 识别, 保存 URL 即可回到历史.
- DeepSeek 与 OpenRouter 通过配置文件切换, 模型可改.
- API Key 只存在于服务端配置与发往 provider 的请求头.

## 构建

需要现有的 Rust stable 工具链与 cargo, 产物依赖系统 glibc.

```bash
cargo build --release
```

产物为 `target/release/folio-chat`, 约 2.3 MB, 已 strip, 不含调试元数据. 体积来自 `Cargo.toml` 的 release profile: `strip = "symbols"`、`lto = "fat"`、`codegen-units = 1`、`panic = "abort"`、`opt-level = "z"`.

## 安装

构建完成后把二进制装到 `~/.local/bin`: 

```bash
cargo build --release
install -Dm700 target/release/folio-chat "$HOME/.local/bin/folio-chat"
```

权限用 700, 只有属主能执行和读取, 按个人习惯固定下来.

`~/.local/bin` 在 PATH 中时直接运行: 

```bash
folio-chat
```

升级时重复这两条命令即可, 配置文件与会话数据不受影响, 仍分别位于 XDG 配置目录与数据目录.

## 配置

复制示例配置并填入 API Key: 

```bash
mkdir -p "${XDG_CONFIG_HOME:-$HOME/.config}/folio-chat"
cp config.example.toml "${XDG_CONFIG_HOME:-$HOME/.config}/folio-chat/config.toml"
```

配置查找顺序, 取第一个: 

1. 命令行 `--config PATH`
2. 环境变量 `FOLIO_CHAT_CONFIG`, 必须是绝对路径
3. `${XDG_CONFIG_HOME:-$HOME/.config}/folio-chat/config.toml`

程序不自动创建配置文件. 文件不存在、TOML 语法错误、字段校验失败时, 向 stderr 打印具体键名并以退出码 2 结束.

### 配置项

| 键 | 默认 | 说明 |
|---|---|---|
| `listen` | `127.0.0.1:8080` | 监听地址 |
| `data_dir` | `${XDG_DATA_HOME}/folio-chat/sessions` | 会话目录, 必须是绝对路径 |
| `active_provider` | 无 | `deepseek` 或 `openrouter` |
| `deepseek.base_url` | `https://api.deepseek.com` | DeepSeek 接口根地址 |
| `deepseek.model` | 无 | 生效时必填 |
| `deepseek.api_key` | 无 | 生效时必填 |
| `openrouter.base_url` | `https://openrouter.ai/api/v1` | OpenRouter 接口根地址 |
| `openrouter.model` | 无 | 生效时必填 |
| `openrouter.api_key` | 无 | 生效时必填 |
| `chat.timeout_secs` | `120` | 单次请求超时, 1 到 600 |
| `chat.max_message_bytes` | `32768` | 单条消息字节上限, 1 到 1048576 |
| `chat.system_prompt` | 无 | 出现时作为 system 消息发送 |

两个 provider 段落可以同时保留, 切换只改 `active_provider` 后重启. `base_url` 只允许 https, 本机地址 `127.0.0.1`、`localhost`、`[::1]` 例外, 用于本地 mock 测试.

## 启动

```bash
./target/release/folio-chat
```

或显式指定配置与监听地址: 

```bash
./target/release/folio-chat --config ~/.config/folio-chat/config.toml --listen 127.0.0.1:8080
```

启动后输出监听的地址、provider 与 model, 不输出 API Key. 浏览器打开 `http://127.0.0.1:8080/`, 服务端会新建会话并跳转到 `/chat/<session_id>`. 打开 `http://127.0.0.1:8080/sessions` 可以按最近使用时间查看并切换历史会话.

## 数据文件

会话文件位于 `data_dir`, 命名 `<session_id>.md`. 每条消息由角色头与动态长度围栏代码块组成, 用户输入里的反引号、伪角色头、空行都不会破坏结构. 文件头记录会话 ID、创建时间、provider 与 model, 创建时间以 UTC 写入. 会话列表里的时间按本机时区显示.

手工编辑文件时保持角色头与围栏格式即可被读取; 格式损坏时会话页返回 500 且原文件不被覆盖. 写入使用临时文件加 fsync 加 rename 的原子替换.

## 测试

```bash
cargo test
```

测试全程离线: 

- 单元测试覆盖配置校验、Session ID 校验、Markdown 往返、HTML 转义与 Markdown 渲染链接过滤.
- 集成测试在进程内启动 mock provider, 覆盖基本对话、连续对话、会话隔离、文件持久化、重启恢复、provider 切换、同会话并发提交、API 失败与超限请求.

## 部署与安全

- 默认只监听 `127.0.0.1`, 不主动暴露到公网.
- 服务没有账户体系, Session URL 就是访问凭据. 把 URL 分享给别人等于分享该会话.
- 页面响应带 CSP, 禁止脚本与外部资源; 助手回答中的原始 HTML 一律转义, 链接只保留 http、https、mailto 与锚点.
- Session ID 为 16 字节系统随机数的十六进制表示, 服务端只接受 32 个小写十六进制字符, 文件访问固定在 `data_dir` 内.
- 会话文件属于明文数据, 备份或迁移时直接复制 `data_dir`.

## 项目边界

不做 Agent、多 Agent、MCP、插件、工具编排、账户与权限体系、任务队列、流式输出、前端 JavaScript、数据库、Redis、联网搜索、Docker 与部署脚本.
