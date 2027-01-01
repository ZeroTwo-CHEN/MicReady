# MicReady

让 Windows 麦克风提前就绪，减少刚按下语音输入键时漏掉的前几个字。

有些麦克风在空闲后需要一段时间才能开始传递声音。MicReady 在系统托盘中运行，通过 WASAPI 共享模式保持一个录音设备开启。它适合录音设备启动较慢的情况，无法补回按键之前说过的话，也无法修复输入法自身的识别错误。

## 下载与使用

**[下载 Windows x64 便携版](https://github.com/ZeroTwo-CHEN/MicReady/releases/latest/download/MicReady.exe)** · [版本记录和 SHA-256 校验文件](https://github.com/ZeroTwo-CHEN/MicReady/releases)

可执行文件由 GitHub Actions 构建。更新前请先从托盘退出旧版本。

1. 将 **MicReady.exe** 放在固定目录并运行。首次使用会跟随 Windows 默认录音设备。
2. 右键单击任务栏通知区域的波形图标，打开 **选择麦克风**。如果图标被折叠，先展开隐藏图标。
3. 选择与语音输入软件相同的设备，或选择 **跟随系统默认**。MicReady 只改变自己的输入源，不修改 Windows 或其他软件的设置。

| 托盘状态 | 含义 |
| --- | --- |
| 绿色波形 | 正在连接或保活，悬停可查看当前设备和状态 |
| 灰色暂停 | 已释放麦克风，双击可恢复 |
| 橙色感叹号 | 等待设备或使用权限，每 4 秒重试。悬停可查看原因和 Windows 错误码（HRESULT） |

双击图标可暂停或恢复。再次启动程序会打开菜单。右键菜单提供登录自启和退出选项，自启默认关闭。

### 选择输入设备

- **固定设备**会记住选中的 Windows 录音端点。拔掉设备后，程序等待它重新连接，不会悄悄切到其他麦克风。重装驱动或更换接口后如端点发生变化，请重新选择。
- **跟随系统默认**会监听 Windows 默认录音设备变更，在下一次处理音频时复核，并每 60 秒主动确认一次。若无法注册通知，则每 4 秒检查一次。
- **暂停期间**也可以更改选择。程序在恢复后才打开新设备。
- **电脑从睡眠中恢复后**，程序会重新打开所选设备。已暂停的保活会继续暂停。

设备需要支持 Windows WASAPI 共享录音。部分蓝牙耳机启用麦克风后会切换通话模式。使用独占录音软件前，可先暂停 MicReady。

启动和恢复时，程序通常每 250 毫秒释放一次音频包。收到数据后，若缓冲区至少能容纳 1 秒音频且包数有余量，处理间隔会延长到 500 毫秒。缓冲区较小、包数过多或出现数据不连续时，程序会使用较短的间隔。

## 隐私与卸载

保活时 Windows 会正常显示麦克风使用提示。程序获取音频包后直接释放缓冲区，不读取音频样本，不保存录音，也不联网。持续开启设备会增加功耗。

设备选择保存在当前用户的 `HKCU\Software\MicReady` 下。启用登录自启后，程序会在当前用户的 Run 项中写入 MicReady。卸载时先取消登录自启，再退出并删除程序文件。若需清除设备偏好，可删除上述 MicReady 设置项。

## 从源码构建

在装有 Rust 工具链和对应 Windows 链接器的 Windows 电脑上，进入项目目录后运行以下命令。

~~~powershell
cargo test --locked
cargo build --release --locked
~~~

可执行文件位于 `target\release\MicReady.exe`。图标已包含在程序内，运行时无需安装 Rust。

## 验证构建来源

从 v1.0.0 之后的版本起，每个 Release 都附带 Sigstore 构建来源证明。请从同一个版本下载 `MicReady.exe` 和 `MicReady.exe.sigstore.json`，在文件所在目录使用 [GitHub CLI](https://cli.github.com/) 验证。

~~~powershell
gh attestation verify ./MicReady.exe --bundle ./MicReady.exe.sigstore.json --repo ZeroTwo-CHEN/MicReady --signer-workflow ZeroTwo-CHEN/MicReady/.github/workflows/release.yml --deny-self-hosted-runners
~~~

如需核对特定版本，请使用对应 Release 页面上的完整命令。它还会检查版本标签和源码提交。也可以在 [GitHub Attestations](https://github.com/ZeroTwo-CHEN/MicReady/attestations) 查看构建记录。

该证明将文件摘要与 GitHub Actions 的构建身份关联。它不提供 Windows Authenticode 发布者签名。首版 v1.0.0 仅提供 SHA-256 校验文件。

## 自动构建

在 [Windows release](https://github.com/ZeroTwo-CHEN/MicReady/actions/workflows/release.yml) 中手动运行工作流会生成 Windows x64 程序和构建证明，不发布 Release。推送与 Cargo.toml 版本匹配的 `v主版本.次版本.修订号` 标签时，工作流会在单元测试、启动检查、文件校验和来源验证全部通过后发布 Release。

## 命令行

| 参数 | 功能 |
| --- | --- |
| /tray | 启动到托盘并省略启动通知 |
| /pause、/resume、/exit | 暂停、恢复、退出已有实例 |
| /status | 通过退出码报告状态。10 保活中，11 已暂停，12 等待设备，13 连接中，14 未运行，15 响应超时 |
| --list | 列出可用录音端点的 ID 和名称。输出只供本机使用 |
| --select default | 在程序退出后设置为跟随系统默认 |
| --select ID | 在程序退出后指定一个可用的录音端点。运行中返回 16，找不到设备返回 17 |

MicReady 是图形程序。在 PowerShell 中用管道接收列表输出，例如 `.\MicReady.exe --list | Out-String`。
