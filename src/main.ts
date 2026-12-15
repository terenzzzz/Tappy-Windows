import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./styles.css";

type SyncConfig = {
  enabled: boolean;
  serverUrl: string;
  apiKey: string;
  apiBaseUrl: string;
  dashboardUrl: string;
  deviceId: string;
  deviceName: string;
};

type AppStatus = {
  todayTotal: number;
  monitoring: boolean;
  paused: boolean;
  syncEnabled: boolean;
  lastSyncAt: number | null;
  lastError: string | null;
  localApiPort: number;
  deviceId: string;
};

const app = document.querySelector<HTMLDivElement>("#app")!;

app.innerHTML = `
  <div class="panel">
    <h1>云同步设置</h1>
    <p class="lead">在网页注册后粘贴 API Key。仅上传按键次数，不上传输入内容。</p>

    <label class="row">
      <input id="enabled" type="checkbox" />
      <span>启用云同步</span>
    </label>

    <div class="field">
      <span class="label">服务器</span>
      <div class="server" id="server"></div>
    </div>

    <div class="field">
      <label class="label" for="apiKey">API Key</label>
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

async function loadConfig() {
  const cfg = await invoke<SyncConfig>("get_sync_config");
  enabledEl.checked = cfg.enabled;
  serverEl.textContent = cfg.apiBaseUrl;
  apiKeyEl.value = cfg.apiKey;
  deviceNameEl.textContent = cfg.deviceName;
  deviceIdEl.textContent = cfg.deviceId;
  deviceIdEl.title = `点击复制 ${cfg.deviceId}`;
}

async function loadStatus() {
  const s = await invoke<AppStatus>("get_app_status");
  const syncLine = s.lastError
    ? `<span class="err" title="${escapeHtml(s.lastError)}">失败：${escapeHtml(truncate(s.lastError, 28))}</span>`
    : s.syncEnabled
      ? `<span class="ok">已启用</span>`
      : "未启用";
  const monitor = s.monitoring ? (s.paused ? "已暂停" : "运行中") : "未启动";

  statusEl.innerHTML = `
    <div class="status-grid">
      <span class="k">今日按键</span><span class="v"><strong>${s.todayTotal.toLocaleString()}</strong></span>
      <span class="k">监听</span><span class="v">${monitor}</span>
      <span class="k">本地 API</span><span class="v">127.0.0.1:${s.localApiPort}</span>
      <span class="k">云同步</span><span class="v">${syncLine}</span>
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

  document.querySelector("#save")!.addEventListener("click", async () => {
    toastEl.textContent = "";
    try {
      await invoke("save_sync_config", {
        enabled: enabledEl.checked,
        apiKey: apiKeyEl.value.trim(),
      });
      toastEl.textContent = "已保存";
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
}

void main();
