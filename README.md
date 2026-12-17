# Tappy Windows

系统托盘统计客户端（Tauri + Rust），当前版本 **1.1.3**。全系统统计按键和鼠标，数据落在本地 SQLite，可选同步到 Tappy Backend，并在托盘内下载安装新版本。

对齐同级仓库：`Tappy-MacOS`、`Tappy-Backend`、`tappy-web`。

## 功能

- 托盘常驻，显示今日按键次数；有更新时标题改为下载进度或「安装中…」
- 全局键盘钩子统计按键与快捷键组合（不记录输入文本或按键顺序）
- 全局鼠标钩子统计左/右/中/前进/后退点击、滚轮格数和移动距离（不记录光标坐标）
- 本地 SQLite（`%APPDATA%\Tappy\tappy.sqlite`），约每 5 秒落盘
- 本机 HTTP API（默认 `127.0.0.1:19283`，与 macOS 一致），含 `/api/mouse` 与 `/api/mouse/history`
- 云同步：`POST /api/v1/heartbeats`，启动约 5 秒后首次上报，之后每 30 秒上报当日快照。当天没有按键也没有鼠标活动时跳过
- 应用内更新：启动约 8 秒后检查，之后每 6 小时检查一次。有新版本时托盘在版本号下一行提示，点击后下载并静默覆盖安装
- 托盘可暂停统计、复制设备名和设备 ID、打开仪表盘、开关开机自启

## 要求

- Windows 10/11
- [Rust](https://www.rust-lang.org/tools/install)（stable）
- [Node.js](https://nodejs.org/) 18+
- Visual Studio Build Tools（MSVC + Windows SDK）。不要用 `x86_64-pc-windows-gnu`：链接时会超过 PE 的 65535 导出上限

## 地址配置

通过 `.env` 配置（可复制 `.env.example`）。开发时放在项目根目录或 `src-tauri/`；安装包会在 exe 同目录没有 `.env` 时写入一份。也可以放在 `%APPDATA%\Tappy\.env`：

```env
DASHBOARD_URL=http://127.0.0.1:5173
API_BASE_URL=http://127.0.0.1:3847
CLIENT_ID=windows/1.1.3
LOCAL_API_PORT=19283
```

## 开发与运行

```bash
npm install
npm run tauri dev
```

发布构建（先编前端，再用 MSVC 编 release）：

```bash
npm run build
cargo build --release --manifest-path src-tauri/Cargo.toml
```

可执行文件：`src-tauri/target/release/tappy.exe`。

打包安装程序需要 [NSIS](https://nsis.sourceforge.io/) 的 `makensis.exe`：

```bash
makensis installer/tappy.nsi
```

安装包输出到 `dist-installer/Tappy_1.1.3_x64-setup.exe`，安装目录为 `%LOCALAPPDATA%\Programs\Tappy`。

## 云同步

1. 启动 `Tappy-Backend` + `tappy-web`，在网页注册账号
2. 托盘菜单 → **云同步设置…**
3. 点 **通过网页登录**，在浏览器完成登录与授权。客户端会在本机 `127.0.0.1` 接收回调，并用 PKCE 换取 API Key。也可以改为手动粘贴 `tp_…`
4. 客户端约每 30 秒上报当日按键和鼠标快照

## 更新

客户端请求 `{API_BASE_URL}/api/v1/releases/latest?platform=windows`。返回版本高于当前版本且地址是 `http` 或 `https` 时，托盘和设置窗口都会提示。点击后下载安装包，等当前进程退出再静默安装并重新打开。

## 隐私

只统计键码次数、快捷键组合次数，以及鼠标点击次数、滚轮格数和移动像素。不记录按键顺序、输入文本或光标坐标。
