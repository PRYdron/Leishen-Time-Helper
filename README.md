# 雷神时长助手 · Windows

游戏退出后忘记暂停加速？这个小工具会在桌面显示倒计时，到点后尝试暂停雷神加速器的付费时长。等待期间重新进游戏会取消倒计时。

![等待加速的悬浮窗](docs/idle.png)

**非官方实验项目 · V4.1.0 · Windows 10 / 11 x64**  
本项目与雷神官方无隶属关系。尚未完成真实账号计费和真实关机验收，建议先在可手动核对的情况下试用。不要仅凭倒计时结束判断已停计。

## 怎么用

1. 启动助手，在「常规」中自动查找雷神或手动选择程序。
2. 打开「自动暂停」。默认开启加速后 5 分钟未进入游戏、游戏退出后 1 分钟会尝试暂停。两项时间都可以修改。
3. 如果没认出游戏，在「游戏进程」中绑定实际游戏程序。不要选择 Steam 等启动器。
4. 倒计时期间可以延长、跳过或立即暂停。若显示未确认，或账号和客户端状态不一致，请打开雷神核对。

[使用说明](docs/USER_GUIDE.md) · [反馈问题](../../issues)

## 数据与限制

助手读取本机雷神日志中的登录会话凭据，通过雷神非公开接口查询余额、提交暂停请求。仅用于自己的账号。客户端更新、网络中断、余额更新延迟和系统关机均可能影响结果。可用性及接口授权情况有待确认。

设置与历史保存在本机。反馈问题请隐去账号、个人路径及登录凭据，不要上传原始日志或数据库。游戏封面从本机 Steam 缓存读取，仓库不包含游戏素材。

## 从源码构建

在 Windows x64 上准备 Rust stable 的 GNU 工具链、MinGW-w64（含 gcc、windres）和可选的 Inno Setup 6。将工具加入 PATH，在项目根目录执行以下 PowerShell 命令。

```powershell
cargo +stable-x86_64-pc-windows-gnu test --workspace --release --locked
cargo +stable-x86_64-pc-windows-gnu build --workspace --release --locked
.\target\release\leishen-daemon.exe --show-ui
```

如需自行打包，先退出助手，再运行以下命令。生成的本地安装包未签名。

```powershell
New-Item -ItemType Directory -Force dist\release
Copy-Item target\release\leishen-*.exe dist\release
ISCC.exe installer\leishen_helper_v41.iss
```

仅预览界面可以单独运行 `leishen-ui.exe --demo idle`，演示模式不会操作账号。
