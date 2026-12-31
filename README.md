# RustClean 净卸

Windows x64 本地软件卸载工具。使用 Rust 和 GPUI Kit 渲染界面。GUI 与 CLI 共用一个可执行文件，运行时无需 Electron、WebView、Node.js 或 Rust 工具链。

## 从安装目录开始

1. 双击 `dist\RustClean.exe`，把安装目录、程序 EXE 或快捷方式拖到窗口中。也可在「强制卸载」页选择路径。
2. 如果识别到注册的程序，优先使用「运行官方卸载程序」。请先保存工作并核对软件名和实际执行的命令。官方卸载器可能删除个人数据，这部分改动无法由净卸撤销。
3. 如果找不到官方卸载程序，核对扫描结果。单独拖入未登记的 EXE 时，候选仅包含这个文件及其同名关联项。要处理整个安装目录，请选择该目录。
4. 只勾选确认属于目标应用且不再需要的文件。选择上级目录会包含其全部内容，不能同时选择子目录。不要隔离工作目录、共享文件或个人资料。
5. 「隔离所选」会移动文件到同一上级目录的 `.RustClean-<UUID>\data`，原盘空间尚未释放。先验证其他软件和个人数据正常，再进入「隔离区」手动永久删除对应备份。**永久删除无法撤销**。恢复遇到同名路径会停止，不覆盖新文件。

### 已安装软件

列表和详情页按需加载 Windows 登记的应用图标。图标缺失或失效时，净卸会在安装目录中查找名称匹配的程序或图标文件，仍找不到时显示软件名首字符。点击「刷新」会重新读取图标。

支持按名称、发布者、路径、拼音及首字母检索，按体积、卸载入口和失效路径筛选。点击一行查看详情。勾选多行可依次运行官方卸载器，取消或结果未确认时停止队列。深度卸载会在确认登记消失后继续扫描。标准卸载只运行官方程序。列表体积来自注册表估算，路径推断会显式标记。

只有已确认的计算机级官方命令在 Windows 返回需要提升权限时才请求 UAC。访问受限的清理项不会自动提权处理。官方程序若自行启动其他进程，可能需要待其完成再手动复扫。

### 正在运行的程序

卸载或隔离确认页会按安装位置或所选文件路径查找正在运行的程序，显示进程 ID 和 EXE 路径。先保存工作，再对指定程序点击「请求正常关闭」，处理保存提示后点击「重新检查」。净卸发送窗口关闭请求，不强制结束进程。若所选目录里仍有检测到的程序运行，隔离会停止。

该检查只能识别可读取路径的进程，无法判断其他程序是否打开了目录里的文件。共享安装目录也可能包含其他程序，请逐一核对。

### 注册表配置和隔离期限

- 仅当已登记的软件或本次卸载快照能提供发布者和产品名时，才会尝试匹配 `HKCU\Software\<发布者>\<产品名>`。符合条件的配置叶键会列入「当前用户的注册表配置」，默认不勾选。系统保留路径、包含子键或链接的项、存在同名冲突的项不提供隔离。
- 隔离把配置键在原父键内改名为 `.RustClean-<UUID>`，保留原值和类型，软件可能恢复默认设置。恢复时不会覆盖重新创建的键。备份内容变化时会阻止恢复或永久清空。注册表备份只能手动处理，不能代替完整的系统备份。
- 文件备份的默认保留期限为 30 天。可在「设置」选择 7、30、60 或 90 天，在「隔离区」查看到期备份并确认清理。新备份会在隔离时和永久删除前读取文件并计算 SHA-256，大目录可能耗时较长。校验不一致会保留备份。
- **到期自动清理默认关闭**。主动启用并确认后，下次启动图形界面时会检查启用后新增的到期文件备份。没有内容校验的旧备份、注册表备份和未完成的操作不参与批量或自动清理。清理结果中的大小为文件逻辑大小。

### 扫描边界

- 快速扫描覆盖安装路径、当前用户的 Local、Roaming、LocalLow、临时目录、ProgramData 和常见快捷方式位置。历史残留可在「残留清理」输入原软件名。扫描期间可以暂停、继续或取消。
- 可选择额外的盘或文件夹。全盘同名结果、自定义规则、其他用户目录和系统关联均只读。部分注册表项、服务、启动项、计划任务、环境变量、文件关联通过名称或路径引用识别。未命中不能证明没有残留。扫描结果按类别折叠，折叠后保留勾选状态。长路径可点击「复制」查看完整内容。
- 程序检查根目录、关键目录、共享安装路径、重解析点、文件 ID、修改时间和体积等信息。权限不足或位置有歧义时可能跳过或阻止操作。该机制无法证明所有文件的真实归属，也不能识别所有个人数据。隔离前仍需人工核对。
- 不要用强制模式处理 Windows 组件、运行库、驱动、安全软件、同步盘或多个应用共用的目录。对于无标准卸载入口的应用，隔离不会自动停用关联服务或清除安装登记。

## 命令行

在 PowerShell 中，GUI 子系统程序通过管道运行便于等待输出。请用实际的名称、ID 或路径替换示例。搜索允许模糊匹配，卸载需精确名称、唯一 ID 或路径。

```powershell
$rc = ".\dist\RustClean.exe"
& $rc --help | Out-Host
& $rc list --json | ConvertFrom-Json
& $rc list --broken | Out-Host
& $rc search "微信" | Out-Host
& $rc info --path "D:\Apps\Example" | Out-Host
& $rc processes --path "D:\Apps\Example" --json | ConvertFrom-Json
& $rc uninstall "Example" --dry-run | Out-Host
& $rc uninstall --force --path "D:\Apps\Example" --dry-run | Out-Host
& $rc scan "Example" --drives C,D --json | ConvertFrom-Json
& $rc clean "Example" --dry-run | Out-Host
& $rc quarantine list | Out-Host
& $rc quarantine expired --json | ConvertFrom-Json
& $rc quarantine purge-expired --dry-run | Out-Host
& $rc history --format html | Set-Content -Encoding utf8 .\report.html
```

执行官方卸载使用 `uninstall "Example"`，加 `--standard` 跳过后续扫描。手动隔离使用 `clean "Example" --select 1,3`，也可以在强制模式下指定 `--select`。没有选择项时仅预览。序号可能随复扫变化，务必核对最终显示的完整路径。恢复用 `quarantine restore <ID>`，永久清空指定备份用 `quarantine purge <ID>`。这些写入操作都需要在交互终端确认。报告支持 txt、json、html。

## 设置和数据

- 默认在 `%LOCALAPPDATA%\RustClean` 存放配置及操作记录。在 EXE 同目录放置空文件 `portable.flag` 后改用同目录的 `RustCleanData`。切换前先处理原隔离区或备份原数据库，记录不会自动迁移。请保管好数据库，它记录恢复所需的路径和标识。
- 右键菜单默认关闭。设置中可以启用当前用户的文件夹、程序和快捷方式菜单。Windows 11 可能需要点击「显示更多选项」。移动 EXE 前请先关闭右键菜单。
- 可在 `settings.toml` 添加只读规则。规则需精确匹配软件名，只接受绝对路径或展开后为绝对路径的环境变量。

```toml
[[rules]]
name = "Example"
paths = ['%LOCALAPPDATA%\Example\Cache']
```

## 构建和验证

使用 Windows x64、Visual Studio C++ 构建工具、Windows SDK、rustup 和 PowerShell 7。项目指定 Rust 1.101.0，提交了 Cargo.lock。首次构建需要下载依赖。在当前工作区复用独立缓存可执行以下命令。

```powershell
$env:CARGO_HOME = "$PWD\.cargo-home"
.\scripts\verify.ps1
```

脚本运行格式检查、Release 工作区测试、严格 Clippy 和编译，然后核对进程查询、目录联接、路径和只读预览，把可执行文件复制到 dist。常规构建可用 `cargo build --release --locked`。

默认测试不写注册表。以下独立集成测试会在当前用户 Software 下创建随机命名的易失测试键，验证隔离、冲突保护、恢复和清空，测试结束后清理测试键。

```powershell
cargo test --locked --workspace --release --lib registry_round_trip -- --ignored --exact
```

## 当前版本边界

v0.2.0 尚未实现系统级注册表、服务和计划任务清理、占用文件的重启删除、安装监控及商店应用支持。界面英文翻译、窗口偏好和完整报告统计仍待完善。暂无真实软件卸载、跨账户权限、Windows 10 兼容性和大规模性能验收。规划见 [设计与验收](docs/设计与验收.md)。
