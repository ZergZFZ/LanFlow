# FlickD 轻启 · Windows 交互预览 3.0.0-alpha.1

这是 Rust + GPUI 的第一轮手感验证版，不是替代 2.5.3 的升级包。解压后直接运行 `flickd-preview.exe`，无需管理员权限。不会修改 WPF 设置、添加自启动或替换系统任务栏。可与原版分开使用。

## 开始试用

- 默认只读加载 `%APPDATA%\FlickD\config.json`，也会识别原版自定义目录定位文件。未找到有效项目时进入演示模式，底栏显示来源。只读指不写工作区，点选实际项目仍然会打开目标。
- 左侧切组，输入名称、别名、拼音首字母或路径片段跨组查找。输入 `jsq` 可在演示中找到计算器。↑ / ↓ 按结果顺序选择，Enter 打开，Esc 先清空搜索、再最小化。单击图标也可打开。
- `Ctrl+Alt+F10` 唤起或最小化，若冲突可从任务栏恢复。点太阳或月亮切换外观；拖动左上角品牌区或内容区标题移动窗口。右上角 × 退出并释放快捷键。没有常驻托盘或双击 Shift 触发器。
- 只支持受信任的本地应用、目录、常见文档和 `.lnk`。快捷方式由 Windows 按原参数启动，请不要使用来源不明的配置。禁用、命令、网址、网络路径和部分扩展名不支持。示例中后续生成的占位项仅用于滚动和搜索测试。
- 本轮不提供增删改、拖拽整理、使用次数写回、截图、OCR 或自动更新。预览不是签名发行版，请不要覆盖原版。退出后直接删除预览目录即可。

在解压目录打开 PowerShell，也可以这样运行：

```powershell
.\flickd-preview.exe --demo 1000               # 不读取个人配置
.\flickd-preview.exe --demo 5000 --light       # 浅色大列表
.\flickd-preview.exe --no-motion               # 关闭跟随动效
.\flickd-preview.exe --config 'D:\备份\config.json'  # 指定可信工作区
```

## 开发与验证

Windows x64，Rust stable MSVC、Visual Studio C++ Build Tools 和 Windows SDK。在 `rust` 目录运行：

```powershell
cargo build --locked --release
cargo test --locked --release
cargo test --locked --release --test preview -- --ignored --nocapture
cargo run --locked --release --example search_timing
pwsh -File ./package.ps1
```

普通测试无需桌面。显式窗口烟测要求解锁的图形桌面，依次运行默认和浅色无动效两种模式，使用 1,000 项演示数据。只对自身组件发出内部操作，不注册快捷键、不启动外部目标；检查网格尺寸、滚动位移、跨组搜索、选择、Esc 返回和实际图标回填。检索基准只测预建数据上的匹配和排序，不含渲染、键盘延迟、启动和图标加载。

优先实测：切到浏览器后反复唤起并立即输入中文，确认首字、输入法候选窗与 Enter；滚动途中快速反向、拖动滚动条、边滚动边筛选；在不同缩放和刷新率的屏幕上移动面板，检查文字清晰度、点击区域及图标是否错位。
