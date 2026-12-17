import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./styles.css";

type SyncConfig = {
  enabled: boolean;
  serverUrl: string;
  apiKey: string;
  username: string;
  apiBaseUrl: string;
  dashboardUrl: string;
  deviceId: string;
  deviceName: string;
};

type LoginSuccess = {
  apiKey: string;
  username: string;
};

type AppStatus = {
  todayTotal: number;
  todayMouseClicks: number;
  todayMouseScroll: number;
  todayMouseDistancePx: number;
  monitoring: boolean;
  paused: boolean;
  syncEnabled: boolean;
  lastSyncAt: number | null;
  lastError: string | null;
  localApiPort: number;
  deviceId: string;
  updateVersion: string | null;
  updateNotes: string | null;
  updateApplying: boolean;
  updateInstalling: boolean;
  updateProgress: number | null;
  updateError: string | null;
};

const app = document.querySelector<HTMLDivElement>("#app")!;

app.innerHTML = `
  <div class="panel">
    <h1>云同步设置</h1>
    <p class="lead">可通过网页登录自动获取 API Key，或手动粘贴。仅上传按键与鼠标的聚合计数，不上传输入内容或光标坐标。</p>

    <label class="row">
      <input id="enabled" type="checkbox" />
      <span>启用云同步</span>
    </label>

    <div class="field">
      <span class="label">服务器</span>
      <div class="server" id="server"></div>
    </div>

    <div class="login-row">
      <button class="primary" id="webLogin" type="button">通过网页登录</button>
      <button class="ghost" id="cancelLogin" type="button" hidden>取消</button>
      <button class="ghost" id="logout" type="button" hidden>退出登录</button>
    </div>
    <div class="account" id="account"></div>

    <div class="field">
      <label class="label" for="apiKey">或手动填写 API Key</label>
      <input id="apiKey" type="text" placeholder="tp_…" autocomplete="off" spellcheck="false" />
    </div>

    <div class="field">
      <span class="label">设备名（点击复制）</span>
      <div class="server clickable" id="deviceName" title="点击复制" role="button" tabindex="0"></div>
    </div>

    <div class="field">
      <span class="label">设备 ID（点击复制）</span>
      <div class="server mono clickable" id="deviceId" title="点击复制" role="button" tabindex="0"></div>
    </div>

    <div class="actions">
      <button class="ghost" id="cancel" type="button">关闭</button>
      <button class="primary" id="save" type="button">保存</button>
    </div>

    <div class="toast" id="toast"></div>

    <div class="status" id="status">加载中…</div>
  </div>
`;

const enabledEl = document.querySelector<HTMLInputElement>("#enabled")!;
const serverEl = document.querySelector<HTMLDivElement>("#server")!;
const apiKeyEl = document.querySelector<HTMLInputElement>("#apiKey")!;
const deviceNameEl = document.querySelector<HTMLDivElement>("#deviceName")!;
const deviceIdEl = document.querySelector<HTMLDivElement>("#deviceId")!;
const toastEl = document.querySelector<HTMLDivElement>("#toast")!;
const statusEl = document.querySelector<HTMLDivElement>("#status")!;
const loginBtn = document.querySelector<HTMLButtonElement>("#webLogin")!;
const cancelLoginBtn = document.querySelector<HTMLButtonElement>("#cancelLogin")!;
const logoutBtn = document.querySelector<HTMLButtonElement>("#logout")!;
const saveBtn = document.querySelector<HTMLButtonElement>("#save")!;
const accountEl = document.querySelector<HTMLDivElement>("#account")!;

let username = "";
let loginInProgress = false;

function errorText(error: unknown) {
  if (typeof error === "string") return error;
  if (error && typeof error === "object" && "message" in error) {
    return String((error as { message: unknown }).message);
  }
  return String(error);
}

function setAccount(text: string, isError = false) {
  accountEl.textContent = text;
  accountEl.classList.toggle("err", isError && text.length > 0);
}

function refreshLoginUi() {
  const hasKey = apiKeyEl.value.trim().length > 0;
  loginBtn.disabled = loginInProgress;
  cancelLoginBtn.hidden = !loginInProgress;
  logoutBtn.hidden = loginInProgress || !hasKey;
  saveBtn.disabled = loginInProgress;
  apiKeyEl.disabled = loginInProgress;
  if (loginInProgress) {
    loginBtn.textContent = "等待网页授权…";
    setAccount("请在浏览器中完成登录与授权");
    return;
  }
  loginBtn.textContent = "通过网页登录";
  const name = username.trim();
  if (name) setAccount(`已登录：${name}`);
  else if (hasKey) setAccount("已保存 API Key");
  else setAccount("");
}

async function loadConfig() {
  const cfg = await invoke<SyncConfig>("get_sync_config");
  serverEl.textContent = cfg.apiBaseUrl;
  deviceNameEl.textContent = cfg.deviceName;
  deviceIdEl.textContent = cfg.deviceId;
  deviceIdEl.title = `点击复制 ${cfg.deviceId}`;
  if (!loginInProgress) {
    enabledEl.checked = cfg.enabled;
    apiKeyEl.value = cfg.apiKey;
    username = cfg.username ?? "";
    refreshLoginUi();
  }
}

async function loadStatus() {
  const s = await invoke<AppStatus>("get_app_status");
  const syncLine = s.lastError
    ? `<span class="err" title="${escapeHtml(s.lastError)}">失败：${escapeHtml(truncate(s.lastError, 28))}</span>`
    : s.syncEnabled
      ? `<span class="ok">已启用</span>`
      : "未启用";
  const monitor = s.monitoring ? (s.paused ? "已暂停" : "运行中") : "未启动";
  let updateLine = "";
  if (s.updateInstalling) {
    const version = s.updateVersion ? ` ${escapeHtml(s.updateVersion)}` : "";
    updateLine = `<span class="k">更新</span><span class="v">正在安装${version}…</span>`;
  } else if (s.updateApplying) {
    const progress =
      s.updateProgress == null ? "正在下载…" : `正在下载 ${s.updateProgress}%`;
    updateLine = `<span class="k">更新</span><span class="v">${progress}</span>`;
  } else if (s.updateVersion) {
    const label = s.updateError
      ? `${escapeHtml(s.updateVersion)} 安装失败，点击重试`
      : `${escapeHtml(s.updateVersion)}，点击安装`;
    const title = escapeHtml(s.updateError || s.updateNotes || "");
    updateLine = `<span class="k">更新</span><span class="v"><button class="link danger" id="openUpdate" type="button" title="${title}">${label}</button></span>`;
  }

  statusEl.innerHTML = `
    <div class="status-grid">
      <span class="k">今日按键</span><span class="v"><strong>${s.todayTotal.toLocaleString()}</strong></span>
      <span class="k">今日鼠标</span><span class="v"><strong>${s.todayMouseClicks.toLocaleString()}</strong> 击 · 滚轮 ${s.todayMouseScroll.toLocaleString()}</span>
      <span class="k">移动距离</span><span class="v">${s.todayMouseDistancePx.toLocaleString()} px</span>
      <span class="k">监听</span><span class="v">${monitor}</span>
      <span class="k">本地 API</span><span class="v">127.0.0.1:${s.localApiPort}</span>
      <span class="k">云同步</span><span class="v">${syncLine}</span>
      ${updateLine}
    </div>
  `;
}

function truncate(text: string, max: number) {
  return text.length > max ? `${text.slice(0, max)}…` : text;
}

function escapeHtml(text: string) {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

async function copyText(text: string, okMsg: string) {
  const value = text.trim();
  if (!value) return;
  try {
    await navigator.clipboard.writeText(value);
    toastEl.textContent = okMsg;
  } catch {
    toastEl.textContent = "复制失败";
  }
}

function bindCopy(el: HTMLElement, okMsg: string) {
  const run = () => {
    void copyText(el.textContent ?? "", okMsg);
  };
  el.addEventListener("click", run);
  el.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      run();
    }
  });
}

async function main() {
  bindCopy(deviceNameEl, "设备名已复制");
  bindCopy(deviceIdEl, "设备 ID 已复制");
  refreshLoginUi();

  statusEl.addEventListener("click", (event) => {
    const target = event.target;
    if (target instanceof Element && target.closest("#openUpdate")) {
      toastEl.textContent = "正在下载更新…";
      void invoke("open_update")
        .then(() => loadStatus())
        .catch((e) => {
          toastEl.textContent = `更新失败：${errorText(e)}`;
        });
    }
  });

  loginBtn.addEventListener("click", async () => {
    if (loginInProgress) return;
    loginInProgress = true;
    toastEl.textContent = "";
    refreshLoginUi();
    try {
      const result = await invoke<LoginSuccess>("start_web_login");
      loginInProgress = false;
      apiKeyEl.value = result.apiKey;
      username = result.username ?? "";
      enabledEl.checked = true;
      refreshLoginUi();
      toastEl.textContent = "已登录";
      await loadStatus();
    } catch (e) {
      loginInProgress = false;
      refreshLoginUi();
      setAccount(errorText(e), true);
    }
  });

  cancelLoginBtn.addEventListener("click", async () => {
    await invoke("cancel_web_login");
  });

  logoutBtn.addEventListener("click", async () => {
    toastEl.textContent = "";
    try {
      await invoke("logout_sync");
      apiKeyEl.value = "";
      username = "";
      refreshLoginUi();
      await loadStatus();
    } catch (e) {
      setAccount(`退出失败：${errorText(e)}`, true);
    }
  });

  saveBtn.addEventListener("click", async () => {
    toastEl.textContent = "";
    try {
      await invoke("save_sync_config", {
        enabled: enabledEl.checked,
        apiKey: apiKeyEl.value.trim(),
      });
      toastEl.textContent = "已保存";
      await loadConfig();
      await loadStatus();
    } catch (e) {
      toastEl.textContent = `保存失败：${String(e)}`;
    }
  });

  document.querySelector("#cancel")!.addEventListener("click", async () => {
    await invoke("hide_settings_window");
  });

  await loadConfig();
  await loadStatus();

  await listen("open-settings", async () => {
    await loadConfig();
    await loadStatus();
  });

  await listen("tray-refresh", async () => {
    await loadStatus();
  });

  await listen("update-progress", async () => {
    await loadStatus();
  });
}

void main();
