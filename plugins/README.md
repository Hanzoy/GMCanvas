# GMCanvas 插件

在「设置 → 插件」中选择「从文件安装…」，打开 UTF-8 JSON 清单。画布插件和 ACP Agent 使用独立的注册表。安装画布插件后，当前画布立即使用新定义，无需编译或重启。

## 画布节点

点击「安装示例」，在画布空白处右键新建「任务清单」，也可以把 `TODO.md` 或 `.todo` 文件拖到空白处。点击「完成下一项」后，进度和正文一起更新。按 Ctrl+Z 撤销，右键标题栏可切换到「显示原始节点」编辑内容。编辑完再切回「显示插件视图」。

| 清单 | 用途 |
| --- | --- |
| [canvas-defaults.json](canvas-defaults.json) | 官方默认插件，注册会话、文字、图片。每次启动从应用内加载。 |
| [canvas-tasks.json](canvas-tasks.json) | 新节点示例，含文件解析、进度、Markdown 和按钮。 |
| [canvas-views.json](canvas-views.json) | 覆盖三种内置节点。为会话和文字添加信息栏，替换图片的正文视图。 |

### 写一个节点

把下面的清单保存为 `reading.json`，安装后既可从右键菜单新建，也可拖入 `NOTES.md`。这个例子把文件名放到正文上方。清单中也单独调整了内置文字节点的宽度。

```json
{
  "kind": "canvas",
  "id": "studio.reading",
  "name": "阅读卡",
  "nodes": [
    {
      "id": "studio.reading.note",
      "title": "阅读卡",
      "menu": "阅读卡节点",
      "icon": "text",
      "width": 380,
      "height": 240,
      "files": ["NOTES.md", ".reading", "D:/demo/plan.md"],
      "default_text": "右键标题栏，切换到原始节点即可编辑。",
      "parse": "file.text",
      "render": [
        "let label = if node.name == \"\" { node.title } else { node.name };",
        "[#{type: \"heading\", text: label}, #{type: \"markdown\", text: node.text}]"
      ]
    },
    { "id": "text", "width": 400 }
  ]
}
```

### 更新与覆盖

- 外层 `id` 标识插件。重新安装同一 ID 的清单会更新整个包，语法错误会保留之前的版本。GMCanvas 保存已安装清单的副本，修改磁盘文件后需要重新安装。官方包 ID `gmcanvas.default` 保留给应用。
- `nodes[].id` 标识节点类型。新类型建议带作者或项目名作为前缀。用 `chat`、`text`、`image` 或其他插件的类型 ID 即可覆盖已有类型。后安装的插件优先，未提供的字段沿用原定义。要切回原生渲染可明确指定 `"render": "native"`。
- `menu` 是菜单文字，`title` 是标题栏标签。会话的独立名称、重命名和 Agent 身份仍由程序管理。`icon` 支持 `text`、`image`、`plus`、`check`、`bolt`、`edit`、`plug`，其他值显示包图标。`width`、`height` 使用画布逻辑点，随可用空间收窄。会话的高度是上限。
- 卸载后会恢复下层定义。画布保存自定义节点的类型、正文和可选来源路径。找不到对应插件时，原始正文仍能显示、编辑和保存。重新安装相同类型后恢复其视图。更换解析器不会改写旧节点，重新导入文件才会再解析。

### 文件解析

从空白处右键「从文件添加…」、拖入本地文件、粘贴复制的文件都会触发匹配。拖进会话输入框的文件仍作对话附件处理。文件名匹配忽略大小写。

1. 完整路径优先，例如 `D:/demo/plan.md`。支持两种斜杠。
2. 其次是文件名，例如 `NOTES.md`。
3. 以点开头的规则匹配后缀。多个规则命中时优先选择最长的后缀，如 `.report.json` 优先于 `.json`。同级冲突时后安装者优先。

自定义类型和 `text` 的 `parse` 脚本接收 `file.name`、`file.text` 和 `file.bytes`，分别表示文件名、去掉 UTF-8 BOM 的文字和原始字节。解析结果是节点正文字符串，可自行约定结构。未提供脚本时按 UTF-8 读取。每个此类文件上限为 1 MiB。图片类型使用宿主解码和本地图片副本，解析其他二进制格式可注册新的类型并读取 `file.bytes`。导入保存快照，编辑不会写回源文件。

### 渲染与交互

`parse` 和 `render` 使用 [Rhai](https://rhai.rs/book/) 脚本，可写成单个字符串或由多行组成的字符串数组。渲染脚本接收当前节点的 `node`，返回组件数组。省略 `render` 的新类型默认使用多行文字编辑器。

| 输入 | 含义 |
| --- | --- |
| `node.id`、`node.title`、`node.dark` | 节点类型、标题、当前是否为深色主题 |
| `node.text`、`node.name` | 节点正文、来源文件名。会话的正文为最近一轮回复，图片的文件名为本地副本名称 |
| `node.agent`、`node.turns`、`node.running` | 会话的 Agent 名称、轮数、是否正在运行 |
| `node.question`、`node.draft` | 会话最近一轮的问题、当前草稿 |

| 组件 `type` | 参数和行为 |
| --- | --- |
| `heading`、`text`、`muted`、`markdown` | `text` 为要显示的文字 |
| `progress` | `value` 为 0.0 到 1.0 的进度 |
| `divider` | 分隔线 |
| `image` | 显示本图片节点的图片，点击预览。可设 `crop` 为 `true` |
| `button` | `label` 指定按钮文字，点击时将 `set` 字符串写入自定义节点、文字节点或会话草稿。不会自动发送消息。图片节点使用自身的更换图片操作 |
| `native` | 在自定义内容下方保留宿主编辑器、图片或完整会话。仅需一次。不放此项即可完全替换正文 |

脚本仅通过上述字段和组件与宿主交互。GMCanvas 没有向脚本注册文件系统、网络、命令执行或账号密钥接口。脚本有运算次数、递归深度与数据大小限制，每次最多返回 128 个组件。运行出错时，视图显示错误和原生内容。请只安装可信插件，尤其是能读取本地对话内容、改变草稿或显示链接的插件。

## 本地 Agent 插件

在「设置 → 插件 → 从文件安装…」选择 JSON 清单。GMCanvas 按清单中的 `command` 查找程序。安装后可在画布对话中选择插件和模型。插件管理自己的账号。仓库中的 `opencode.json` 可直接连接本机的 `opencode acp`。

```json
{
  "id": "studio-agent",
  "name": "Studio Agent",
  "command": "node",
  "args": ["./adapter.mjs"]
}
```

`id` 是会话保存的插件标识。`command` 可以是 PATH 中的程序、绝对路径或相对清单的程序路径。以 `./` 或 `../` 开头的参数也按清单所在目录解析。请将适配器保留在原位置。Windows 上可以用 `windows_path` 指定相对于 PATH 目录的备用可执行文件路径。

程序在当前项目目录启动，通过标准输入和输出交换 ACP JSON-RPC 消息，每行一条。日志写入标准错误。GMC 使用 `initialize`、`session/new` 和 `session/prompt` 发起对话，读取 `agent_message_chunk` 文本。填有模型 ID 时，GMC 通过 ACP 配置选项或 `session/set_model` 切换模型。交互式权限请求会收到 `cancelled`。

插件可通过 `session/update` 发送 `plan`、`tool_call` 和 `tool_call_update`。节点按 `toolCallId` 更新同一行，展示状态、文件路径和面向用户的文本输出。执行记录会随节点保存。请勿在工具标题或输出中包含凭据。

默认使用 Agent 自己的登录和模型配置。支持通过环境变量指定服务商的适配器，可在清单中增加 `connection`。在「设置 → Agent」展开该插件，点击「添加账号」设置 API 连接。用户在对话里选中协议兼容的 API 账号后，GMC 把连接地址和密钥传给本次启动的插件进程。

```json
"connection": {
  "protocol": "chat_completions",
  "base_url_env": "STUDIO_API_BASE",
  "api_key_env": "STUDIO_API_KEY"
}
```

可选协议为 `chat_completions`、`responses` 和 `anthropic`。
