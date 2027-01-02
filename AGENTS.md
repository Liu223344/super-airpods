# AGENTS.md

## Agent 工作规范：改功能必须同步 i18n 与 CLI / MCP

改动任何用户可见的功能（UI 文案、设置项、托盘菜单、设备行为、IPC 能力）时，下面两处是交付的一部分，不是可选项。只改功能不同步它们，视为未完成。

### 1. i18n 多语言

- 语言文件在 `crates/wair-app/locales/`（50+ 个 `<语言代码>.json`）。`en-US.json` 是键的唯一来源，`zh-CN.json` 是中文基准，英文兜底所有缺失键。
- 新增或修改用户可见文案一律走翻译键（`wair_core::locale` / `wair-app` 的 `i18n.rs`），禁止在代码里硬编码中文或英文字符串。
- 新增键必须同步写入全部语言文件；至少保证 en-US 与 zh-CN 准确，其余语言给出可用翻译。删除键时同步清理所有语言文件，不留死键。
- 若 CLI（`crates/wair-cli`）也展示该文案，注意它的 `i18n.rs` 通过 `include_str!` 内嵌部分语言文件，新增键要覆盖这些语言。
- 验证：`cargo test --locked --workspace` 会加载并校验语言文件；改动后至少跑 locale 相关测试。

### 2. CLI 与 MCP

- CLI 在 `crates/wair-cli/src/main.rs`，MCP 服务器在 `crates/wair-cli/src/mcp.rs`（工具：`get_status`、`list_devices`、`get_battery`、`connect`、`disconnect`、`set_listening_mode`）。
- 功能新增、行为变化或参数变化时，检查 CLI 子命令与 MCP 工具是否需要同步：新增能力补对应命令/工具；参数、枚举值变化时同步 schema 与描述。
- MCP 工具名与 schema 是对外契约，不要随意改名；确需变更时更新 `mcp.rs` 中的守护测试 `every_tool_keeps_its_name_and_schema`。
- MCP 工具与参数描述同样走 i18n（`mcp.*` 键），新增工具时补齐全部语言的描述键。
- 验证：`cargo test --locked -p wair-cli`。

### 提交前检查清单

1. 功能代码改完，`rg` 确认没有遗留硬编码文案。
2. 所有语言文件的键集合一致（新增/删除已同步）。
3. CLI 与 MCP 已同步或明确说明为何不涉及。
4. `cargo test --locked --workspace` 通过后再 commit。
