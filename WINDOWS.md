# blip 0.11.1+win.1 · Windows x64

这是 [yb90928/blip-windows](https://github.com/yb90928/blip-windows) 的非官方 Windows 版。基于上游 [v0.11.1](https://github.com/picogeeks/blip/releases/tag/v0.11.1)，包含其后至 [1269b7b](https://github.com/picogeeks/blip/commit/1269b7b085bdbb66fe40a815662172e768320f6f) 的更新。MIT 许可，保留 picogeeks 署名。界面为英文。

## 运行与升级

从 [Releases](https://github.com/yb90928/blip-windows/releases/latest) 下载 blip.exe 或解压 x64 ZIP。在程序目录打开 PowerShell，执行 `.\blip.exe`。无需 WSL、Rust 或管理员权限。建议使用 Windows Terminal，最低 80×24，推荐 120×35。

升级时按 Q 关闭旧版，保留旧 EXE 和个人数据备份。用新 EXE 替换旧文件，不必重新添加 PATH。运行 `blip --version` 应显示 `blip 0.11.1+win.1`。历史库首次打开时自动升级，请勿在升级中途停止程序。

## 测速和用量

```powershell
blip                                      # 交互面板
blip --cli --duration 4 --max-bytes 25    # 每阶段最多 25 MB
blip --cli --download-only --max-bytes 25 # 只测下载
blip --bufferbloat --max-bytes 50         # 观察网络繁忙时的延迟
blip --list-servers --trusted-only
blip --fastest --cli --max-bytes 50
blip --history 10 --privacy
blip --history 0 --privacy --export history.csv
blip --doctor --offline --no-color
```

**注意变化：** 旧参数 --size 25、50、100 对应每阶段 4、8、12 秒，不再指定固定 MB。默认 8 秒档，常规上限为下载 1000 MB、上传 500 MB。高速线路会自动提高上限，最高可达 10 GB。流量受限时务必加 --max-bytes，单位 MB，按阶段计算，不包含测速协议等额外开销。

主界面 R 测速、Esc 取消、S 切档、G 选节点、Enter 查看历史详情、E 导出、P 切换隐私、C 切换主题、N 切换字符模式、? 帮助、Q 退出。历史可排序、筛选，D 删除前要求确认。中文路径支持 UTF-8 BOM 配置。

## 两台机器之间测速

新增的 --serve 来自上游主分支。默认 `blip --serve` 仅在本机 127.0.0.1:5210 监听，不会随程序安装而常驻。要在可信局域网使用，在服务端执行 `blip --serve --bind <本机局域网地址>`，另一台机器按照服务端屏幕提示连接。默认生成临时配对码，不要公开分享；传输为 HTTP，使用后按 Q 停止服务。建议使用私有网络或已加密的 VPN，勿在公网开放端口。

## Windows 网络兼容

部分代理会把 speed.cloudflare.com 解析到 198.18.0.0/15。仅当地址全部属于该范围，且服务器与内置 Cloudflare 域名、三个 HTTPS 地址及固定参数完全匹配时，Windows 版才接受这类代理地址。连接时再次校验，保留 TLS 证书和域名验证，不跟随重定向。其他远程节点仍按上游规则校验。

## 隐私和更新

默认数据目录为 %USERPROFILE%\.blip，含 history.db、config.json 和缓存。支持 BLIP_HOME、BLIP_CONFIG 和 --db。--privacy 控制显示和导出，并非数据库加密。临时测速使用 `blip --cli --privacy --no-save --max-bytes 25`。完全离线的环境检查用 --doctor --offline。程序的 --check-update 查询上游版本；Windows 独立版升级命令打开本 Fork 的发布页，不会自动替换程序。

## 设置用户 PATH（可选）

1. 新建目录 `%LOCALAPPDATA%\Programs\Blip`，将 `blip.exe` 放进去。
2. 在开始菜单搜索“编辑帐户的环境变量”，选择用户变量里的 `Path` → 编辑 → 新建，填入 `%LOCALAPPDATA%\Programs\Blip`。添加的是文件夹，不是 exe 文件名。保留其他条目。
3. 关闭所有 Windows Terminal 窗口，再打开 PowerShell。输入 `Get-Command blip` 检查路径，然后使用 `blip --cli`。如果终端仍继承了旧环境，注销 Windows 后重新登录。
4. 卸载时只移除本次添加的 Path 条目和程序文件。无需改动系统级 Path。

## 从源码构建

只有自行编译才需要 Rust stable x64 和相应 C 工具链。可用 MSVC（含 Windows SDK）或 MinGW-w64；本次为 x86_64-pc-windows-gnu。MinGW 编译时，源码、Rust、工具链与 Cargo 缓存路径应尽量使用纯英文，运行成品则可以使用中文目录。源码包根目录执行：

    .\build-windows.ps1

或者依次执行 cargo test --locked 和 cargo build --release --locked。脚本将测试后生成的文件放在 dist-win；手工编译的程序位于 target\release\blip.exe。
