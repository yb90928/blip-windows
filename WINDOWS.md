# blip 0.6.3+win.1 · Windows x64

基于 [picogeeks/blip](https://github.com/picogeeks/blip/commit/244e38623b465d694dd4608e7abb8699642303a5) 的非官方 Windows 移植版，保留原作者署名和 MIT 许可。程序为原生 x64 可执行文件，界面与命令保持上游英文。无需 WSL、Python、Rust 或管理员权限。建议使用 Windows Terminal，窗口至少 80×24，推荐 120×35。

## 第一次使用

解压后，在 blip.exe 所在文件夹右键「在终端中打开」，运行：

    .\blip.exe

也可双击 blip.exe。界面打开时会联网查询网络信息；按 R 才开始吞吐量测试。首次想节省流量可运行：

    .\blip.exe --size 25 --privacy --no-update-check

| 键 | 功能 |
|---|---|
| R / Esc | 测速 / 取消本次测试 |
| S | 在 25、50、100 MB 三档下载量间切换；对应上传 10、20、25 MB |
| ↑ ↓ / Enter | 浏览历史 / 查看详情，Esc 关闭详情 |
| C / T | 切换主题 / 切换速度与延迟趋势（宽屏可见） |
| P | 切换隐私显示 |
| D | 删除选中记录，立即生效 |
| Q | 退出；在弹窗中先关闭弹窗 |

## 设置用户 PATH（可选）

1. 新建目录 `%LOCALAPPDATA%\Programs\Blip`，将 `blip.exe` 放进去。
2. 在开始菜单搜索“编辑帐户的环境变量”，选择用户变量里的 `Path` → 编辑 → 新建，填入 `%LOCALAPPDATA%\Programs\Blip`。添加的是文件夹，不是 exe 文件名。保留其他条目。
3. 关闭所有 Windows Terminal 窗口，再打开 PowerShell。输入 `Get-Command blip` 检查路径，然后使用 `blip --cli`。如果终端仍继承了旧环境，注销 Windows 后重新登录。
4. 卸载时只移除本次添加的 Path 条目和程序文件。无需改动系统级 Path。

## 命令行

    .\blip.exe --cli --size 25
    .\blip.exe --json --privacy --no-save --size 25
    .\blip.exe --history 10 --privacy
    .\blip.exe --history 0 --json > history.json
    .\blip.exe --doctor --offline --no-color
    .\blip.exe --help

--json、--csv、--simple 单独使用都会启动测速。要导出已有记录，请带 --history。自动化时请显式使用 CLI 参数；重定向交互界面会返回 2。若字体缺少方框字符，可尝试 --no-unicode --no-color。可用 --theme nord 或 --theme catppuccin 切换配色。

## 网络与本地记录

- 默认走 speed.cloudflare.com，必要时沿用上游的第三方信息或测速备用服务。网速受测试节点、VPN 和网络路由影响。Windows 通过系统接口表与路由识别网卡；多网卡、隧道和代理的判断仅供参考。
- 默认数据目录：%USERPROFILE%\.blip（history.db、config.json、update.json）。可通过 BLIP_HOME 改目录，--db 指定数据库，BLIP_CONFIG 单独指定配置。配置用 UTF-8，可有 BOM。例如：{"size":25,"privacy":true,"theme":"nord"}。
- --privacy 只遮挡显示和导出，历史库仍可能记录真实 IP 和网络信息。不希望保留测速记录时，请使用 --cli --privacy --no-save。完全离线诊断用 --doctor --offline。
- --check-update 查的是原项目发布版本，不是 Windows 移植版。Windows 下复制的是打开上游发布页的命令，不自动安装或替换文件。--no-update-check 可关闭本次后台检查。
- 移除程序只需删除解压出的程序文件；个人历史库独立保留。升级时保留旧 exe 即可切回。

## 从源码构建

只有自行编译才需要 Rust stable x64 和相应 C 工具链。可用 MSVC（含 Windows SDK）或 MinGW-w64；本次为 x86_64-pc-windows-gnu。MinGW 编译时，源码、Rust、工具链与 Cargo 缓存路径应尽量使用纯英文，运行成品则可以使用中文目录。源码包根目录执行：

    .\build-windows.ps1

或者依次执行 cargo test --locked 和 cargo build --release --locked。脚本将测试后生成的文件放在 dist-win；手工编译的程序位于 target\release\blip.exe。
