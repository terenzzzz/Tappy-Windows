# Tappy Windows

系统托盘按键统计客户端（Tauri + Rust）：全系统按键计数、本地 SQLite、可选同步到 Tappy Backend。

对齐同级仓库：`Tappy-MacOS`、`Tappy-Backend`、`tappy-web`。

## 功能

- 托盘常驻，显示今日按键次数
- 全局键盘钩子统计按键与快捷键组合（不记录输入文本/顺序）
- 本地 SQLite（`%APPDATA%\Tappy\tappy.sqlite`），约每 5 秒落盘
- 本机 HTTP API（默认 `127.0.0.1:19283`，与 macOS 一致）
- 云同步：`POST /api/v1/heartbeats`，约每 30 秒上报当日快照

## 要求

- Windows 10/11
- [Rust](https://www.rust-lang.org/tools/install)（stable）
- [Node.js](https://nodejs.org/) 18+
- 二选一编译工具链：
  - **推荐**：Visual Studio Build Tools（MSVC + Windows SDK）
  - 或 WinLibs MinGW（本仓库默认 `.cargo/config.toml` 指向 `x86_64-pc-windows-gnu`）

## 地址配置

通过 `.env` 配置（可复制 `.env.example`）。开发时放在项目根目录或 `src-tauri/`；发布后也可放在 exe 同目录或 `%APPDATA%\Tappy\.env`：

```env
DASHBOARD_URL=http://127.0.0.1:5173
API_BASE_URL=http://127.0.0.1:3847
CLIENT_ID=windows/1.0.0
LOCAL_API_PORT=19283
```

## 开发与运行

```bash
npm install
npm run tauri dev
```

构建可执行文件：

```bash
npm run tauri build
```

产物：`src-tauri/target/x86_64-pc-windows-gnu/release/tappy.exe`（托盘常驻，无主窗口）。

打包安装程序（需已安装 [NSIS](https://nsis.sourceforge.io/)）：

```bash
npm run installer
```

安装包输出到：`dist-installer/Tappy_1.0.0_x64-setup.exe`。

## 云同步

1. 启动 `Tappy-Backend` + `tappy-web`，在网页注册账号  
2. 托盘菜单 → **云同步设置…**  
3. 点 **通过网页登录**，在浏览器完成登录与授权。客户端会在本机 `127.0.0.1` 接收回调，并用 PKCE 换取 API Key。也可以改为手动粘贴 `tp_…`  
4. 客户端约每 30 秒上报当日按键次数快照  

## 隐私

只统计键码次数与快捷键组合次数，不记录按键顺序或输入文本。
