import { useMemo, useRef, useState } from "react";
import {
  MonitorSmartphone, Volume2, Lock, LockOpen, Square, History, RefreshCw,
  Usb, Wifi, Plus, Pin, Play, RotateCw, Copy, Trash2, ChevronDown, ChevronUp,
  Terminal, Eraser, Zap, Unplug, PlugZap, Monitor, CircleAlert,
  CheckCircle2, XCircle, Info, Search, Minus, X, LayoutGrid, PackageSearch,
  PictureInPicture2, Smartphone,
} from "lucide-react";

/* ---------- types ---------- */
type CardStatus = "running" | "stopped";
interface ScreenCard {
  id: number;
  kind: "main" | "virtual";
  title: string;
  status: CardStatus;
  pid: number | null;
  x: number; y: number; w: number; h: number;
  resW: number; resH: number; dpi: number;
  fps: number; bitrate: number; codec: string;
  volume: number;
  pinned: boolean;
  serial: string;
  deviceName: string;
  appName?: string;
  pkg?: string;
  color?: string;
  borderless: boolean;
}
interface LogLine { id: number; time: string; level: "cmd" | "ok" | "warn" | "err" | "info"; text: string; }
interface Params {
  resW: number; resH: number; dpi: number; fps: number; bitrate: number;
  codec: string; audio: boolean; audioCodec: string; title: string;
  stayAwake: boolean; turnScreenOff: boolean; fullscreen: boolean;
  alwaysOnTop: boolean; noControl: boolean;
  borderless: boolean; floatingToolbar: boolean; rememberPos: boolean;
}
interface UserApp { name: string; pkg: string; color: string; }
interface Popup {
  id: number; cardId: number; title: string; pkg?: string; color?: string;
  x: number; y: number; w: number; h: number;
  pinned: boolean; minimized: boolean; borderless: boolean; z: number;
  resLabel: string;
}

const now = () => new Date().toTimeString().slice(0, 8);
let pidSeed = 13120;
const nextPid = () => (pidSeed += 137);

/* 指定设备上的用户 App（模拟 pm list packages -3 的结果，图标用首字母占位） */
const USER_APPS: UserApp[] = [
  { name: "微信", pkg: "com.tencent.mm", color: "#1aad19" },
  { name: "哔哩哔哩", pkg: "tv.danmaku.bili", color: "#e86a92" },
  { name: "抖音", pkg: "com.ss.android.ugc.aweme", color: "#3a3f4a" },
  { name: "Chrome", pkg: "com.android.chrome", color: "#3b78d6" },
  { name: "设置", pkg: "com.android.settings", color: "#5b6472" },
  { name: "QQ", pkg: "com.tencent.mobileqq", color: "#2f9be8" },
  { name: "支付宝", pkg: "com.eg.android.AlipayGphone", color: "#1677ff" },
  { name: "淘宝", pkg: "com.taobao.taobao", color: "#e86a2a" },
  { name: "高德地图", pkg: "com.autonavi.minimap", color: "#2a9d8f" },
  { name: "网易云音乐", pkg: "com.netease.cloudmusic", color: "#c62f2f" },
  { name: "知乎", pkg: "com.zhihu.android", color: "#2f6fd0" },
  { name: "小红书", pkg: "com.xingin.xhs", color: "#e03a4e" },
  { name: "京东", pkg: "com.jingdong.app.mall", color: "#d93a3a" },
  { name: "美团", pkg: "com.sankuai.meituan", color: "#c9a227" },
  { name: "文件", pkg: "com.google.android.documentsui", color: "#7a6a3a" },
  { name: "相机", pkg: "com.google.android.GoogleCamera", color: "#4a5568" },
];

const initialCards: ScreenCard[] = [
  { id: 1, kind: "main", title: "主镜像 · Pixel 8 Pro", status: "running", pid: 12840, x: 120, y: 80, w: 540, h: 1200, resW: 1080, resH: 2400, dpi: 420, fps: 60, bitrate: 8, codec: "h264", volume: 70, pinned: false, serial: "3A271FDJG001KX", deviceName: "Pixel 8 Pro", borderless: false },
  { id: 2, kind: "virtual", title: "虚拟屏 1", status: "running", pid: 12996, x: 700, y: 80, w: 1280, h: 720, resW: 1920, resH: 1080, dpi: 240, fps: 60, bitrate: 8, codec: "h264", volume: 70, pinned: true, serial: "3A271FDJG001KX", deviceName: "Pixel 8 Pro", borderless: true },
  { id: 3, kind: "virtual", title: "虚拟屏 2", status: "stopped", pid: null, x: 700, y: 840, w: 960, h: 540, resW: 1280, resH: 720, dpi: 160, fps: 30, bitrate: 4, codec: "h265", volume: 70, pinned: false, serial: "3A271FDJG001KX", deviceName: "Pixel 8 Pro", borderless: true },
];

const initialLogs: LogLine[] = [
  { id: 1, time: "09:41:02", level: "cmd", text: "$ adb devices" },
  { id: 2, time: "09:41:02", level: "info", text: "3A271FDJG001KX    device    Pixel 8 Pro" },
  { id: 3, time: "09:41:05", level: "cmd", text: "$ scrcpy -s 3A271FDJG001KX --max-fps=60 --video-bit-rate=8M --stay-awake" },
  { id: 4, time: "09:41:06", level: "ok", text: "主镜像已启动，PID 12840" },
  { id: 5, time: "09:41:19", level: "cmd", text: "$ scrcpy -s 3A271FDJG001KX --new-display=1920x1080/240 --window-borderless" },
  { id: 6, time: "09:41:20", level: "ok", text: "虚拟屏 1 已以无边框窗口弹出，PID 12996" },
  { id: 7, time: "09:41:31", level: "cmd", text: "$ adb -s 3A271FDJG001KX shell pm list packages -3" },
  { id: 8, time: "09:41:31", level: "ok", text: `已获取 Pixel 8 Pro 的 ${USER_APPS.length} 个用户 App` },
];

const PRESETS: { name: string; p: Partial<Params> }[] = [
  { name: "1080p", p: { resW: 1920, resH: 1080, dpi: 240, fps: 60, bitrate: 8 } },
  { name: "720p", p: { resW: 1280, resH: 720, dpi: 160, fps: 60, bitrate: 4 } },
  { name: "2K", p: { resW: 2560, resH: 1440, dpi: 320, fps: 60, bitrate: 16 } },
];

/* ---------- small components ---------- */
function Btn({ children, onClick, variant = "default", title, className = "" }: {
  children: React.ReactNode; onClick?: () => void;
  variant?: "default" | "primary" | "danger" | "ghost" | "active";
  title?: string; className?: string;
}) {
  const styles = {
    default: "bg-[var(--panel-2)] border-[var(--border)] text-[var(--text)] hover:bg-[#2b303a] hover:border-[#3d4552]",
    primary: "bg-[#2563b8] border-[#2f74d1] text-white hover:bg-[#2b6fc9]",
    danger: "bg-[#3a2326] border-[#5c3138] text-[#f0a3a3] hover:bg-[#47292e]",
    ghost: "bg-transparent border-transparent text-[var(--muted)] hover:bg-[var(--panel-2)] hover:text-[var(--text)]",
    active: "bg-[var(--accent-dim)] border-[var(--accent)] text-[#bcd8ff]",
  }[variant];
  return (
    <button type="button" title={title} onClick={onClick}
      className={`inline-flex items-center justify-center gap-1.5 rounded border px-2.5 py-1 text-[12px] leading-5 whitespace-nowrap transition-colors ${styles} ${className}`}>
      {children}
    </button>
  );
}

function SectionTitle({ children, right }: { children: React.ReactNode; right?: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-2 px-3 pt-2.5 pb-1.5">
      <h2 className="text-[12px] font-semibold tracking-wide text-[var(--muted)]">{children}</h2>
      {right}
    </div>
  );
}

function Toggle({ on, onChange, label, mono }: { on: boolean; onChange: (v: boolean) => void; label: string; mono?: string }) {
  return (
    <button type="button" role="switch" aria-checked={on} onClick={() => onChange(!on)}
      className="flex w-full items-center justify-between gap-2 rounded px-1.5 py-[4px] text-left hover:bg-[var(--panel-2)]">
      <span className="min-w-0">
        <span className="block text-[12.5px] leading-4">{label}</span>
        {mono && <span className="mono block text-[10.5px] leading-4 text-[var(--faint)]">{mono}</span>}
      </span>
      <span className={`relative h-[18px] w-[34px] shrink-0 rounded-full transition-colors ${on ? "bg-[#2563b8]" : "bg-[#39404c]"}`}>
        <span className={`absolute top-[2px] h-[14px] w-[14px] rounded-full bg-white transition-all ${on ? "left-[18px]" : "left-[2px]"}`} />
      </span>
    </button>
  );
}

function Field({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <label className="block">
      <span className="mb-1 block text-[11.5px] text-[var(--muted)]">{label}</span>
      {children}
    </label>
  );
}

/* App 图标：首字母彩色占位，不渲染任何画面 */
function AppIcon({ name, color, size = 36 }: { name: string; color?: string; size?: number }) {
  return (
    <span aria-hidden
      className="grid shrink-0 place-items-center font-semibold text-white select-none"
      style={{
        width: size, height: size, fontSize: Math.round(size * 0.44),
        borderRadius: Math.round(size * 0.24),
        background: `linear-gradient(150deg, ${color ?? "#3a4250"} 0%, ${color ?? "#3a4250"}cc 100%)`,
        boxShadow: "inset 0 1px 0 rgba(255,255,255,.25), 0 1px 3px rgba(0,0,0,.45)",
      }}>
      {name.slice(0, 1)}
    </span>
  );
}

/* ---------- app ---------- */
export default function App() {
  const [globalVol, setGlobalVol] = useState(70);
  const [locked, setLocked] = useState(true);
  const [tab, setTab] = useState<"usb" | "wifi">("usb");
  const [selectedSerial, setSelectedSerial] = useState("3A271FDJG001KX");
  const [wifiAddr, setWifiAddr] = useState("192.168.1.100:5555");
  const [wifiConnected, setWifiConnected] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [cards, setCards] = useState<ScreenCard[]>(initialCards);
  const [logs, setLogs] = useState<LogLine[]>(initialLogs);
  const [logOpen, setLogOpen] = useState(true);
  const [statusText, setStatusText] = useState("已连接 Pixel 8 Pro（USB）");
  const [params, setParams] = useState<Params>({
    resW: 1920, resH: 1080, dpi: 240, fps: 60, bitrate: 8,
    codec: "h264", audio: true, audioCodec: "opus", title: "虚拟屏",
    stayAwake: true, turnScreenOff: false, fullscreen: false,
    alwaysOnTop: false, noControl: false,
    borderless: true, floatingToolbar: true, rememberPos: true,
  });
  /* 用户 App */
  const [appsOpen, setAppsOpen] = useState(true);
  const [appsFetched, setAppsFetched] = useState(true);
  const [fetchingApps, setFetchingApps] = useState(false);
  const [appSearch, setAppSearch] = useState("");
  const [selectedApp, setSelectedApp] = useState<UserApp>(USER_APPS[0]);
  const [launchMode, setLaunchMode] = useState<"main" | "new" | "existing">("new");
  const [targetCardId, setTargetCardId] = useState<number>(2);
  /* 无边框弹出窗口 */
  const [popups, setPopups] = useState<Popup[]>([]);
  const idRef = useRef(100);
  const logIdRef = useRef(100);
  const zRef = useRef(50);
  const lastPosRef = useRef<{ x: number; y: number } | null>(null);
  const snapshotRef = useRef<ScreenCard[] | null>(null);
  const dragRef = useRef<{ id: number; dx: number; dy: number } | null>(null);

  const runningCount = cards.filter((c) => c.status === "running").length;
  const virtualCount = cards.filter((c) => c.kind === "virtual").length;
  const virtualCards = cards.filter((c) => c.kind === "virtual");
  const deviceName = wifiConnected ? wifiAddr : "Pixel 8 Pro";
  const deviceSerial = wifiConnected ? wifiAddr : selectedSerial;

  const log = (level: LogLine["level"], text: string) =>
    setLogs((ls) => [...ls.slice(-120), { id: ++logIdRef.current, time: now(), level, text }]);

  /* volume */
  const onGlobalVol = (v: number) => {
    setGlobalVol(v);
    if (locked) setCards((cs) => cs.map((c) => ({ ...c, volume: v })));
  };
  const onToggleLock = () => {
    const next = !locked;
    setLocked(next);
    if (next) {
      setCards((cs) => cs.map((c) => ({ ...c, volume: globalVol })));
      log("info", `全局音量锁定已开启，全部窗口同步为 ${globalVol}`);
    } else {
      log("info", "全局音量锁定已关闭，各窗口可单独调节音量");
    }
  };
  const onCardVol = (id: number, v: number) =>
    setCards((cs) => cs.map((c) => (c.id === id ? { ...c, volume: v } : c)));

  /* commands */
  const commandFor = (
    p: { resW: number; resH: number; dpi: number; fps: number; bitrate: number; codec: string },
    kind: "main" | "virtual",
    extra?: { pkg?: string; borderless?: boolean; serial?: string },
  ) => {
    const parts = [`scrcpy -s ${extra?.serial ?? deviceSerial}`];
    if (kind === "virtual") parts.push(`--new-display=${p.resW}x${p.resH}/${p.dpi}`);
    parts.push(`--max-fps=${p.fps}`, `--video-bit-rate=${p.bitrate}M`, `--video-codec=${p.codec}`);
    if (kind === "virtual" && extra?.borderless) parts.push("--window-borderless");
    if (extra?.pkg) parts.push(`--start-app=${extra.pkg}`);
    return parts.join(" ");
  };

  /* ---------- 无边框弹出窗口 ---------- */
  const openPopup = (card: ScreenCard) => {
    const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
    const w = Math.min(460, Math.max(260, vw - 24));
    const h = Math.round((w * card.resH) / Math.max(1, card.resW)) + 8;
    const cascade = (popups.length % 4) * 36;
    const base = params.rememberPos && lastPosRef.current
      ? lastPosRef.current
      : { x: Math.max(12, Math.min(card.x, vw - w - 12)), y: 96 + cascade };
    const x = Math.max(8, Math.min(base.x + (params.rememberPos ? 0 : cascade), vw - w - 8));
    const y = Math.max(8, base.y);
    setPopups((ps) => [
      ...ps.filter((p) => p.cardId !== card.id),
      {
        id: ++idRef.current, cardId: card.id, title: card.title,
        pkg: card.pkg, color: card.color, x, y, w, h: Math.min(h, 560),
        pinned: card.pinned, minimized: false, borderless: card.borderless,
        z: ++zRef.current, resLabel: `${card.resW}×${card.resH} / ${card.dpi}dpi`,
      },
    ]);
    if (params.rememberPos) lastPosRef.current = { x, y };
  };

  const closePopup = (p: Popup) => {
    setPopups((ps) => ps.filter((x) => x.id !== p.id));
    setCards((cs) => cs.map((c) => (c.id === p.cardId ? { ...c, status: "stopped" as CardStatus, pid: null } : c)));
    log("info", `已关闭无边框窗口「${p.title}」，对应 scrcpy 进程已停止`);
    setStatusText(`${p.title} 窗口已关闭`);
  };
  const minimizePopup = (p: Popup) => {
    setPopups((ps) => ps.map((x) => (x.id === p.id ? { ...x, minimized: true } : x)));
    log("info", `「${p.title}」已最小化（进程继续运行）`);
  };
  const restorePopup = (p: Popup) =>
    setPopups((ps) => ps.map((x) => (x.id === p.id ? { ...x, minimized: false, z: ++zRef.current } : x)));
  const pinPopup = (p: Popup) => {
    setPopups((ps) => ps.map((x) => (x.id === p.id ? { ...x, pinned: !x.pinned } : x)));
    setCards((cs) => cs.map((c) => (c.id === p.cardId ? { ...c, pinned: !p.pinned } : c)));
    log("info", `「${p.title}」${p.pinned ? "已取消置顶" : "已置顶（always-on-top）"}`);
  };

  const onPopupPointerDown = (e: React.PointerEvent, p: Popup) => {
    if ((e.target as HTMLElement).closest("button")) return;
    dragRef.current = { id: p.id, dx: e.clientX - p.x, dy: e.clientY - p.y };
    setPopups((ps) => ps.map((x) => (x.id === p.id ? { ...x, z: ++zRef.current } : x)));
    const move = (ev: PointerEvent) => {
      const d = dragRef.current;
      if (!d) return;
      const nx = Math.max(0, Math.min(ev.clientX - d.dx, window.innerWidth - 80));
      const ny = Math.max(0, Math.min(ev.clientY - d.dy, window.innerHeight - 48));
      setPopups((ps) => ps.map((x) => (x.id === d.id ? { ...x, x: nx, y: ny } : x)));
      if (params.rememberPos) lastPosRef.current = { x: nx, y: ny };
    };
    const up = () => {
      dragRef.current = null;
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  /* ---------- 用户 App ---------- */
  const fetchApps = () => {
    setFetchingApps(true);
    log("cmd", `$ adb -s ${deviceSerial} shell pm list packages -3`);
    window.setTimeout(() => {
      setFetchingApps(false);
      setAppsFetched(true);
      log("ok", `已获取 ${deviceName} 的 ${USER_APPS.length} 个用户 App（-3 仅第三方）`);
      setStatusText(`${deviceName}：${USER_APPS.length} 个用户 App`);
    }, 550);
  };

  const filteredApps = USER_APPS.filter((a) => {
    const q = appSearch.trim().toLowerCase();
    return !q || a.name.toLowerCase().includes(q) || a.pkg.toLowerCase().includes(q);
  });

  const launchApp = (app: UserApp) => {
    setSelectedApp(app);
    if (launchMode === "main") {
      const pid = nextPid();
      const card: ScreenCard = {
        id: ++idRef.current, kind: "main", title: `${app.name} · 主镜像`,
        status: "running", pid, x: 120, y: 80, w: 540, h: 1200,
        resW: 1080, resH: 2400, dpi: 420, fps: params.fps, bitrate: params.bitrate,
        codec: params.codec, volume: locked ? globalVol : 70, pinned: params.alwaysOnTop,
        serial: deviceSerial, deviceName, appName: app.name, pkg: app.pkg,
        color: app.color, borderless: false,
      };
      setCards((cs) => [...cs, card]);
      log("cmd", `$ ${commandFor(card, "main", { pkg: app.pkg })}`);
      log("ok", `${app.name}（${app.pkg}）已在主镜像启动，PID ${pid}`);
      setStatusText(`${app.name} · 主镜像运行中`);
      return;
    }
    if (launchMode === "existing") {
      const target = cards.find((c) => c.id === targetCardId && c.kind === "virtual") ?? virtualCards[0];
      if (!target) {
        log("warn", "没有可用的虚拟屏，请先新建虚拟屏或改用「新建虚拟屏启动」");
        setStatusText("没有可用的虚拟屏");
        return;
      }
      const pid = nextPid();
      const updated: ScreenCard = {
        ...target, title: app.name, status: "running", pid,
        appName: app.name, pkg: app.pkg, color: app.color,
        serial: deviceSerial, deviceName, borderless: params.borderless,
        volume: locked ? globalVol : target.volume,
      };
      setCards((cs) => cs.map((c) => (c.id === target.id ? updated : c)));
      log("cmd", `$ ${commandFor(updated, "virtual", { pkg: app.pkg, borderless: params.borderless })}`);
      log("ok", `${app.name} 已在已有虚拟屏「${target.title}」启动，PID ${pid}${params.borderless ? "，无边框窗口弹出" : ""}`);
      setStatusText(`${app.name} 已在虚拟屏启动`);
      openPopup(updated);
      return;
    }
    /* 新建虚拟屏（默认） */
    const pid = nextPid();
    const card: ScreenCard = {
      id: ++idRef.current, kind: "virtual", title: app.name,
      status: "running", pid,
      x: params.rememberPos && lastPosRef.current ? Math.round(lastPosRef.current.x) : 700 + (virtualCount % 3) * 40,
      y: params.rememberPos && lastPosRef.current ? Math.round(lastPosRef.current.y) : 80 + (virtualCount % 3) * 40,
      w: Math.round(params.resW / 1.5), h: Math.round(params.resH / 1.5),
      resW: params.resW, resH: params.resH, dpi: params.dpi, fps: params.fps,
      bitrate: params.bitrate, codec: params.codec,
      volume: locked ? globalVol : 70, pinned: params.alwaysOnTop,
      serial: deviceSerial, deviceName, appName: app.name, pkg: app.pkg,
      color: app.color, borderless: params.borderless,
    };
    setCards((cs) => [...cs, card]);
    log("cmd", `$ ${commandFor(card, "virtual", { pkg: app.pkg, borderless: params.borderless })}`);
    log("ok", `${app.name}（${app.pkg}）已在新虚拟屏启动，PID ${pid}，${params.resW}×${params.resH} / ${params.dpi}dpi${params.borderless ? "，无边框窗口已弹出" : ""}`);
    setStatusText(`${app.name} · 新虚拟屏运行中`);
    openPopup(card);
  };

  /* ---------- 窗口卡片 ---------- */
  const addVirtual = (p: Params, source: string) => {
    const n = virtualCount + 1;
    const title = p.title.trim() && p.title.trim() !== "虚拟屏" ? p.title.trim() : `虚拟屏 ${n}`;
    const pid = nextPid();
    const card: ScreenCard = {
      id: ++idRef.current, kind: "virtual", title, status: "running", pid,
      x: 700 + (n % 3) * 40, y: 80 + (n % 3) * 40,
      w: Math.round(p.resW / 1.5), h: Math.round(p.resH / 1.5),
      resW: p.resW, resH: p.resH, dpi: p.dpi, fps: p.fps,
      bitrate: p.bitrate, codec: p.codec,
      volume: locked ? globalVol : 70, pinned: p.alwaysOnTop,
      serial: deviceSerial, deviceName, borderless: p.borderless,
    };
    setCards((cs) => [...cs, card]);
    log("cmd", `$ ${commandFor(p, "virtual", { borderless: p.borderless })}`);
    log("ok", `${title} 已启动（${source}），PID ${pid}${p.borderless ? "，无边框窗口已弹出" : ""}`);
    setStatusText(`${title} 运行中`);
    openPopup(card);
  };

  const newDefault = () =>
    addVirtual({ ...params, resW: 1920, resH: 1080, dpi: 240, fps: 60, bitrate: 8, codec: "h264", title: "虚拟屏", alwaysOnTop: false }, "默认参数");
  const newCustom = () => addVirtual(params, "自定义参数");

  const stopCard = (c: ScreenCard) => {
    setCards((cs) => cs.map((x) => (x.id === c.id ? { ...x, status: "stopped", pid: null } : x)));
    setPopups((ps) => ps.filter((p) => p.cardId !== c.id));
    log("info", `${c.title} 已停止`);
    setStatusText(`${c.title} 已停止`);
  };
  const startCard = (c: ScreenCard) => {
    const pid = nextPid();
    const updated = { ...c, status: "running" as CardStatus, pid };
    setCards((cs) => cs.map((x) => (x.id === c.id ? updated : x)));
    log("cmd", `$ ${commandFor(c, c.kind, { pkg: c.pkg, borderless: c.borderless, serial: c.serial })}`);
    log("ok", `${c.title} 已启动，PID ${pid}`);
    setStatusText(`${c.title} 运行中`);
    if (c.kind === "virtual") openPopup(updated);
  };
  const restartCard = (c: ScreenCard) => {
    const pid = nextPid();
    const updated = { ...c, status: "running" as CardStatus, pid };
    setCards((cs) => cs.map((x) => (x.id === c.id ? updated : x)));
    log("cmd", `$ ${commandFor(c, c.kind, { pkg: c.pkg, borderless: c.borderless, serial: c.serial })}`);
    log("ok", `${c.title} 已重启，新 PID ${pid}`);
    setStatusText(`${c.title} 已重启`);
    if (c.kind === "virtual") openPopup(updated);
  };
  const togglePin = (c: ScreenCard) => {
    setCards((cs) => cs.map((x) => (x.id === c.id ? { ...x, pinned: !x.pinned } : x)));
    setPopups((ps) => ps.map((p) => (p.cardId === c.id ? { ...p, pinned: !c.pinned } : p)));
    log("info", `${c.title} ${c.pinned ? "已取消置顶" : "已置顶（always-on-top）"}`);
  };
  const copyCard = (c: ScreenCard) => {
    const pid = nextPid();
    const copy: ScreenCard = {
      ...c, id: ++idRef.current, kind: "virtual",
      title: c.appName ?? (c.kind === "main" ? `虚拟屏 ${virtualCount + 1}` : `${c.title} 副本`),
      status: "running", pid, x: c.x + 40, y: c.y + 40,
    };
    setCards((cs) => [...cs, copy]);
    log("cmd", `$ ${commandFor(copy, "virtual", { pkg: copy.pkg, borderless: copy.borderless })}`);
    log("ok", `已按「${c.title}」参数新建 ${copy.title}，PID ${pid}`);
    openPopup(copy);
  };
  const deleteCard = (c: ScreenCard) => {
    setCards((cs) => cs.filter((x) => x.id !== c.id));
    setPopups((ps) => ps.filter((p) => p.cardId !== c.id));
    log("warn", `${c.title} 已删除${c.status === "running" ? "（进程已终止）" : ""}`);
    setStatusText(`${c.title} 已删除`);
  };
  const popupForCard = (c: ScreenCard) => {
    const existing = popups.find((p) => p.cardId === c.id);
    if (existing) {
      restorePopup(existing);
      log("info", `「${c.title}」无边框窗口已置于最前`);
    } else {
      openPopup(c);
      log("info", `「${c.title}」无边框窗口已弹出 @ (${c.x}, ${c.y})`);
    }
  };

  const stopAll = () => {
    snapshotRef.current = cards;
    setCards((cs) => cs.map((c) => ({ ...c, status: "stopped" as CardStatus, pid: null })));
    setPopups([]);
    log("warn", `已停止全部窗口（${runningCount} 个进程），弹出窗口已关闭`);
    setStatusText("全部窗口已停止");
  };
  const restoreSession = () => {
    const snap = snapshotRef.current;
    if (snap && snap.length) {
      setCards(snap.map((c) => (c.status === "running" ? { ...c, pid: nextPid() } : c)));
      log("ok", `已恢复上次会话：${snap.filter((c) => c.status === "running").length} 个窗口重新启动`);
    } else {
      setCards(initialCards.map((c) => (c.status === "running" ? { ...c, pid: nextPid(), volume: locked ? globalVol : c.volume } : c)));
      log("cmd", "$ scrcpy -s 3A271FDJG001KX --stay-awake");
      log("cmd", "$ scrcpy -s 3A271FDJG001KX --new-display=1920x1080/240 --window-borderless");
      log("ok", "已恢复上次会话：主镜像 + 虚拟屏 1");
    }
    setStatusText("已恢复上次会话");
  };

  /* devices */
  const refreshDevices = () => {
    setRefreshing(true);
    log("cmd", "$ adb devices");
    window.setTimeout(() => {
      setRefreshing(false);
      log("info", "3A271FDJG001KX    device    Pixel 8 Pro");
      log("warn", "R5CX41ABCDE       unauthorized    SM-S9280");
      setStatusText("设备列表已刷新：1 台可用，1 台未授权");
    }, 450);
  };
  const wifiConnect = () => {
    if (wifiConnected) {
      setWifiConnected(false);
      log("cmd", `$ adb disconnect ${wifiAddr}`);
      log("info", `已断开 WiFi 连接 ${wifiAddr}`);
      setStatusText("WiFi 已断开");
    } else {
      setWifiConnected(true);
      setAppsFetched(false);
      log("cmd", `$ adb connect ${wifiAddr}`);
      log("ok", `connected to ${wifiAddr}，已设为指定设备，请重新获取用户 App`);
      setStatusText(`已通过 WiFi 连接 ${wifiAddr}`);
    }
  };
  const wirelessDebug = () => {
    log("cmd", "$ adb tcpip 5555");
    log("info", "restarting in TCP mode port: 5555");
    window.setTimeout(() => {
      setWifiConnected(true);
      log("cmd", `$ adb connect ${wifiAddr}`);
      log("ok", `无线调试已开启并连接 ${wifiAddr}，现在可拔掉 USB 线`);
      setStatusText(`无线调试已连接 ${wifiAddr}`);
    }, 500);
  };

  const applyPreset = (name: string, p: Partial<Params>) => {
    setParams((prev) => ({ ...prev, ...p }));
    log("info", `已应用预设 ${name}：${p.resW}×${p.resH} / ${p.dpi}dpi / ${p.fps}fps / ${p.bitrate}M`);
  };
  const activePreset = PRESETS.find(
    (pr) => pr.p.resW === params.resW && pr.p.resH === params.resH && pr.p.dpi === params.dpi,
  )?.name;

  const previewCmd = useMemo(() => {
    const parts = [
      `scrcpy -s ${deviceSerial}`,
      `--new-display=${params.resW}x${params.resH}/${params.dpi}`,
      `--max-fps=${params.fps}`,
      `--video-bit-rate=${params.bitrate}M`,
      `--video-codec=${params.codec}`,
    ];
    if (params.borderless) parts.push("--window-borderless");
    if (!params.audio) parts.push("--no-audio");
    else parts.push(`--audio-codec=${params.audioCodec}`);
    if (params.stayAwake) parts.push("--stay-awake");
    if (params.turnScreenOff) parts.push("--turn-screen-off");
    if (params.fullscreen) parts.push("--fullscreen");
    if (params.alwaysOnTop) parts.push("--always-on-top");
    if (params.noControl) parts.push("--no-control");
    if (selectedApp) parts.push(`--start-app=${selectedApp.pkg}`);
    if (params.title.trim()) parts.push(`--window-title="${params.title.trim()}"`);
    return parts.join(" ");
  }, [params, deviceSerial, selectedApp]);

  const devices = [
    { serial: "3A271FDJG001KX", name: "Pixel 8 Pro", state: "device" as const },
    { serial: "R5CX41ABCDE", name: "SM-S9280", state: "unauthorized" as const },
  ];
  const connected = wifiConnected || selectedSerial === "3A271FDJG001KX";
  const launchLabel =
    launchMode === "main" ? "在主镜像启动" :
    launchMode === "existing" ? "在指定虚拟屏启动" : "在新虚拟屏启动";

  return (
    <div data-safe-area-inset-root
      style={{ boxSizing: "border-box", paddingTop: "var(--safe-area-inset-top)" }}
      className="flex min-h-dvh flex-col overflow-x-clip bg-[var(--bg)] text-[var(--text)] lg:h-dvh">

      {/* ===== 标题栏 / 工具栏 ===== */}
      <header className="shrink-0 border-b border-[var(--border)] bg-[var(--titlebar)]">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-2 px-3 py-2">
          <div className="flex min-w-0 items-center gap-2">
            <span className="grid h-7 w-7 shrink-0 place-items-center rounded bg-[#2563b8] text-white">
              <MonitorSmartphone size={16} />
            </span>
            <div className="min-w-0 leading-tight">
              <div className="truncate text-[13.5px] font-semibold">Scrcpy GPUI Manager</div>
              <div className="mono text-[10px] text-[var(--faint)]">scrcpy-gpui.exe · Rust + GPUI</div>
            </div>
            <span className="ml-1 hidden items-center gap-1.5 rounded-full border border-[#2c4a3a] bg-[#1c2b23] px-2 py-[2px] text-[11px] text-[#8fd6ae] sm:inline-flex"
              title="单实例锁已持有，重复启动只会唤起本窗口">
              <span className="dot-live h-[7px] w-[7px] rounded-full bg-[var(--green)]" />
              单实例运行中
            </span>
          </div>

          <div className="mx-1 hidden h-6 w-px bg-[var(--border)] xl:block" />

          {/* 全局音量 */}
          <div className={`flex items-center gap-2 rounded border px-2.5 py-1 ${locked ? "border-[var(--accent)] bg-[var(--accent-dim)]/40" : "border-[var(--border-soft)] bg-[var(--panel-3)]"}`}>
            <Volume2 size={15} className={locked ? "text-[var(--accent)]" : "text-[var(--muted)]"} />
            <span className="text-[12px] text-[var(--muted)]">全局音量</span>
            <input type="range" min={0} max={100} value={globalVol} aria-label="全局音量"
              onChange={(e) => onGlobalVol(Number(e.target.value))}
              className={`w-24 sm:w-32 ${locked ? "vol-locked" : ""}`}
              style={{ ["--fill" as string]: `${globalVol}%` }} />
            <span className={`mono w-8 text-right text-[13px] font-semibold ${locked ? "text-[#bcd8ff]" : ""}`}>{globalVol}</span>
            <button type="button" onClick={onToggleLock} aria-pressed={locked}
              title={locked ? "音量已锁定：全部窗口跟随全局音量，点击解锁" : "点击锁定：全部窗口跟随全局音量"}
              className={`inline-flex items-center gap-1 rounded border px-2 py-[3px] text-[12px] transition-colors ${
                locked
                  ? "border-[var(--accent)] bg-[#2563b8] text-white"
                  : "border-[var(--border)] bg-[var(--panel-2)] text-[var(--muted)] hover:text-[var(--text)]"}`}>
              {locked ? <Lock size={13} /> : <LockOpen size={13} />}
              {locked ? "🔒 已锁定" : "未锁定"}
            </button>
          </div>

          <div className="ml-auto flex flex-wrap items-center gap-2">
            <Btn onClick={restoreSession} title="按上次的窗口布局与参数重新启动">
              <History size={14} /> 一键恢复上次会话
            </Btn>
            <Btn variant="danger" onClick={stopAll} title="终止全部 scrcpy 进程">
              <Square size={13} /> 全部停止
            </Btn>
            <span aria-hidden className="ml-1 hidden select-none items-center gap-3 pl-1 text-[13px] text-[var(--faint)] md:flex">
              <span>─</span><span>▢</span><span>✕</span>
            </span>
          </div>
        </div>
      </header>

      {/* ===== 三栏主体 ===== */}
      <div className="grid min-h-0 flex-1 grid-cols-1 lg:grid-cols-[232px_minmax(0,1fr)_284px]">

        {/* ----- 左侧窄栏：设备连接 + 指定设备 ----- */}
        <aside className="border-b border-[var(--border)] bg-[var(--panel)] lg:min-h-0 lg:overflow-y-auto lg:border-r lg:border-b-0">
          <SectionTitle right={
            <span className="inline-flex items-center gap-1.5 text-[11px] text-[var(--muted)]">
              <span className={`h-2 w-2 rounded-full ${connected ? "dot-live bg-[var(--green)]" : "bg-[var(--red)]"}`} />
              {connected ? "已连接" : "未连接"}
            </span>
          }>设备与连接</SectionTitle>

          <div className="px-3">
            <div className="grid grid-cols-2 rounded border border-[var(--border)] bg-[var(--inset)] p-[3px]" role="tablist" aria-label="连接方式">
              {([["usb", "USB", Usb], ["wifi", "WiFi", Wifi]] as const).map(([key, label, Icon]) => (
                <button key={key} type="button" role="tab" aria-selected={tab === key} onClick={() => setTab(key)}
                  className={`inline-flex items-center justify-center gap-1.5 rounded-[3px] py-1 text-[12.5px] transition-colors ${
                    tab === key ? "bg-[#2b303a] font-semibold text-white shadow-sm" : "text-[var(--muted)] hover:text-[var(--text)]"}`}>
                  <Icon size={14} /> {label}
                  {key === "wifi" && wifiConnected && <span className="h-[6px] w-[6px] rounded-full bg-[var(--green)]" />}
                </button>
              ))}
            </div>
          </div>

          {tab === "usb" ? (
            <div className="px-3 pt-2.5 pb-3">
              <div className="space-y-2">
                {devices.map((d) => {
                  const sel = selectedSerial === d.serial && !wifiConnected;
                  const ok = d.state === "device";
                  return (
                    <button key={d.serial} type="button" disabled={!ok}
                      onClick={() => {
                        setSelectedSerial(d.serial);
                        setWifiConnected(false);
                        setAppsFetched(true);
                        setStatusText(`指定设备：${d.name}（USB）`);
                        log("info", `指定设备切换为 ${d.name}（${d.serial}）`);
                      }}
                      className={`w-full rounded border px-2.5 py-2 text-left transition-colors ${
                        sel && ok
                          ? "border-[var(--accent)] bg-[var(--accent-dim)]/35"
                          : "border-[var(--border-soft)] bg-[var(--panel-3)]"} ${ok ? "hover:border-[#3d4552]" : "cursor-not-allowed opacity-75"}`}>
                      <span className="flex items-center gap-2">
                        <span className={`h-2 w-2 shrink-0 rounded-full ${ok ? "dot-live bg-[var(--green)]" : "bg-[var(--amber)]"}`} />
                        <span className="min-w-0 flex-1 truncate text-[13px] font-medium">{d.name}</span>
                        {sel && ok && <span className="shrink-0 rounded bg-[#2563b8] px-1.5 py-[1px] text-[10.5px] text-white">指定设备</span>}
                        {!ok && <CircleAlert size={14} className="shrink-0 text-[var(--amber)]" />}
                      </span>
                      <span className="mono mt-1 block truncate pl-4 text-[11px] text-[var(--faint)]">{d.serial}</span>
                      <span className={`mt-[2px] block pl-4 text-[11.5px] ${ok ? "text-[#8fd6ae]" : "text-[var(--amber)]"}`}>
                        {ok ? "USB 已连接 · 可投屏" : "未授权 · 请在手机上点「允许 USB 调试」"}
                      </span>
                    </button>
                  );
                })}
              </div>
              <Btn onClick={refreshDevices} className="mt-2.5 w-full">
                <RefreshCw size={14} className={refreshing ? "animate-spin" : ""} />
                {refreshing ? "刷新中…" : "刷新设备列表"}
              </Btn>
              <p className="mono mt-2 text-[10.5px] leading-4 text-[var(--faint)]">$ adb devices</p>
            </div>
          ) : (
            <div className="px-3 pt-2.5 pb-3">
              <Field label="设备地址 IP:端口">
                <input type="text" value={wifiAddr} onChange={(e) => setWifiAddr(e.target.value)}
                  className="mono w-full px-2 py-[6px] text-[12.5px]" placeholder="192.168.1.100:5555" />
              </Field>
              <div className="mt-2.5 grid grid-cols-2 gap-2">
                <Btn variant={wifiConnected ? "danger" : "primary"} onClick={wifiConnect}>
                  {wifiConnected ? <><Unplug size={14} /> 断开</> : <><PlugZap size={14} /> 连接</>}
                </Btn>
                <Btn onClick={() => { setWifiAddr("192.168.1.100:5555"); log("info", "已填入上次的 WiFi 地址 192.168.1.100:5555"); }}>
                  填入上次地址
                </Btn>
              </div>
              <Btn onClick={wirelessDebug} className="mt-2 w-full" title="adb tcpip 5555 后自动连接">
                <Zap size={14} className="text-[var(--amber)]" /> 一键开启无线调试
              </Btn>
              <div className="mt-2.5 flex items-center gap-2 rounded border border-[var(--border-soft)] bg-[var(--panel-3)] px-2.5 py-2 text-[12px]">
                <span className={`h-2 w-2 shrink-0 rounded-full ${wifiConnected ? "dot-live bg-[var(--green)]" : "bg-[#4a5361]"}`} />
                <span className="min-w-0 [overflow-wrap:anywhere]">
                  {wifiConnected ? <>WiFi 已连接 <span className="mono">{wifiAddr}</span></> : "WiFi 未连接（需与电脑同一局域网）"}
                </span>
              </div>
              <p className="mono mt-2 text-[10.5px] leading-4 text-[var(--faint)]">
                $ adb tcpip 5555<br />$ adb connect {wifiAddr || "IP:5555"}
              </p>
            </div>
          )}

          <div className="mx-3 mb-3 rounded border border-[var(--accent)]/50 bg-[var(--accent-dim)]/25 px-2.5 py-2">
            <div className="flex items-center gap-1.5 text-[11px] font-semibold tracking-wide text-[#bcd8ff]">
              <Smartphone size={12} /> 当前指定设备
            </div>
            <div className="mt-1 truncate text-[13px] font-semibold">{deviceName}</div>
            <div className="mono truncate text-[11px] text-[var(--muted)]">{deviceSerial} · {wifiConnected ? "WiFi / TCP" : "USB"}</div>
            <Btn variant="primary" onClick={fetchApps} className="mt-2 w-full">
              <PackageSearch size={14} className={fetchingApps ? "animate-pulse" : ""} />
              {fetchingApps ? "获取中…" : "获取该设备用户 App"}
            </Btn>
            <p className="mono mt-1.5 text-[10px] leading-4 break-all text-[var(--faint)]">
              $ adb -s {deviceSerial} shell pm list packages -3
            </p>
          </div>

          <div className="mx-3 mb-3 rounded border border-[var(--border-soft)] bg-[var(--panel-3)] px-2.5 py-2">
            <div className="text-[11px] font-semibold tracking-wide text-[var(--muted)]">当前会话</div>
            <dl className="mono mt-1.5 space-y-1 text-[11.5px] text-[var(--muted)]">
              <div className="flex justify-between gap-2"><dt>运行窗口</dt><dd className="text-[var(--text)]">{runningCount} / {cards.length}</dd></div>
              <div className="flex justify-between gap-2"><dt>弹出窗口</dt><dd className="text-[var(--text)]">{popups.length} 个</dd></div>
              <div className="flex justify-between gap-2"><dt>音量</dt><dd className="text-[var(--text)]">{globalVol}{locked ? "（锁定）" : ""}</dd></div>
            </dl>
            <p className="mt-2 text-[10.5px] leading-4 text-[var(--faint)]">无实时预览，降低 GPU 消耗；窗口卡片与弹出窗口只显示 App 图标。</p>
          </div>
        </aside>

        {/* ----- 中间：上部用户 App，下部窗口管理 ----- */}
        <main className="min-w-0 bg-[var(--bg)] lg:min-h-0 lg:overflow-y-auto">
          {/* 用户 App 区（可折叠） */}
          <section className="border-b border-[var(--border)] bg-[var(--panel)]/60">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 px-3 pt-2.5 pb-2">
              <LayoutGrid size={15} className="shrink-0 text-[var(--accent)]" />
              <h1 className="text-[14px] font-semibold">用户 App</h1>
              <span className="min-w-0 truncate text-[12px] text-[var(--muted)]">
                {deviceName} · {appsFetched ? `${USER_APPS.length} 个` : "尚未获取"}
              </span>
              <span className="hidden text-[10.5px] text-[var(--faint)] xl:inline">无实时预览，降低 GPU 消耗</span>
              <div className="ml-auto flex items-center gap-1.5">
                <Btn onClick={fetchApps} title={`adb -s ${deviceSerial} shell pm list packages -3`}>
                  <RefreshCw size={13} className={fetchingApps ? "animate-spin" : ""} />
                  {fetchingApps ? "获取中…" : "获取用户 App"}
                </Btn>
                <Btn variant="ghost" onClick={() => setAppsOpen(!appsOpen)} aria-expanded={appsOpen}
                  title={appsOpen ? "折叠 App 区" : "展开 App 区"}>
                  {appsOpen ? <ChevronUp size={15} /> : <ChevronDown size={15} />}
                  {appsOpen ? "折叠" : "展开"}
                </Btn>
              </div>
            </div>

            {appsOpen && (
              <div className="px-3 pb-2.5">
                {!appsFetched ? (
                  <div className="flex flex-wrap items-center gap-2 rounded border border-dashed border-[var(--border)] px-3 py-3 text-[12.5px] text-[var(--muted)]">
                    <span>尚未获取 {deviceName} 的用户 App。</span>
                    <Btn variant="primary" onClick={fetchApps}>
                      <PackageSearch size={14} /> 获取用户 App
                    </Btn>
                    <span className="mono text-[10.5px] text-[var(--faint)]">pm list packages -3</span>
                  </div>
                ) : (
                  <>
                    <div className="flex flex-wrap items-center gap-2">
                      <label className="relative min-w-[180px] flex-1 sm:max-w-[280px]">
                        <Search size={14} className="pointer-events-none absolute top-1/2 left-2 -translate-y-1/2 text-[var(--faint)]" />
                        <input type="text" value={appSearch} onChange={(e) => setAppSearch(e.target.value)}
                          placeholder="搜索 App 名 / 包名" aria-label="搜索 App"
                          className="w-full py-[5px] pr-2 pl-7 text-[12.5px]" />
                      </label>
                      {/* 启动方式 */}
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="text-[12px] text-[var(--muted)]">启动方式</span>
                        <div className="flex rounded border border-[var(--border)] bg-[var(--inset)] p-[3px]" role="radiogroup" aria-label="启动方式">
                          {([["main", "主镜像"], ["new", "新建虚拟屏"], ["existing", "指定虚拟屏"]] as const).map(([key, label]) => (
                            <button key={key} type="button" role="radio" aria-checked={launchMode === key}
                              onClick={() => setLaunchMode(key)}
                              className={`rounded-[3px] px-2 py-[3px] text-[12px] whitespace-nowrap transition-colors ${
                                launchMode === key ? "bg-[#2b303a] font-semibold text-white" : "text-[var(--muted)] hover:text-[var(--text)]"}`}>
                              {label}
                            </button>
                          ))}
                        </div>
                        {launchMode === "existing" && (
                          <select value={targetCardId} onChange={(e) => setTargetCardId(Number(e.target.value))}
                            aria-label="选择已有虚拟屏" className="max-w-[170px] px-1.5 py-[5px] text-[12.5px]">
                            {virtualCards.length === 0 && <option value={0}>（无虚拟屏）</option>}
                            {virtualCards.map((c) => (
                              <option key={c.id} value={c.id}>
                                {c.title} · {c.resW}×{c.resH}{c.status === "running" ? " · 运行中" : " · 已停止"}
                              </option>
                            ))}
                          </select>
                        )}
                      </div>
                    </div>

                    {/* App 网格：图标 + 名称 + 包名，单击选中，双击启动 */}
                    <div className="mt-2 max-h-[216px] overflow-y-auto pr-0.5">
                      {filteredApps.length === 0 ? (
                        <p className="py-4 text-center text-[12.5px] text-[var(--muted)]">没有匹配「{appSearch}」的 App。</p>
                      ) : (
                        <div className="grid grid-cols-2 gap-1.5 sm:grid-cols-3 xl:grid-cols-4">
                          {filteredApps.map((app) => {
                            const sel = selectedApp.pkg === app.pkg;
                            return (
                              <button key={app.pkg} type="button"
                                onClick={() => setSelectedApp(app)}
                                onDoubleClick={() => launchApp(app)}
                                title={`${app.name} · ${app.pkg}（双击${launchLabel}）`}
                                aria-pressed={sel}
                                className={`flex min-w-0 items-center gap-2 rounded border px-2 py-[7px] text-left transition-colors ${
                                  sel
                                    ? "border-[var(--accent)] bg-[var(--accent-dim)]/45 shadow-[0_0_0_1px_var(--accent)]"
                                    : "border-[var(--border-soft)] bg-[var(--panel-3)] hover:border-[#3d4552] hover:bg-[var(--panel-2)]"}`}>
                                <AppIcon name={app.name} color={app.color} size={34} />
                                <span className="min-w-0 flex-1">
                                  <span className="block truncate text-[12.5px] leading-4 font-medium">{app.name}</span>
                                  <span className="mono block truncate text-[10px] leading-4 text-[var(--faint)]">{app.pkg}</span>
                                </span>
                                {sel && <CheckCircle2 size={14} className="shrink-0 text-[var(--accent)]" />}
                              </button>
                            );
                          })}
                        </div>
                      )}
                    </div>

                    <div className="mt-2 flex flex-wrap items-center gap-2">
                      <span className="flex min-w-0 items-center gap-2 text-[12px] text-[var(--muted)]">
                        <AppIcon name={selectedApp.name} color={selectedApp.color} size={22} />
                        <span className="min-w-0 truncate">
                          已选 <b className="text-[var(--text)]">{selectedApp.name}</b>
                          <span className="mono ml-1.5 text-[10.5px] text-[var(--faint)]">{selectedApp.pkg}</span>
                        </span>
                      </span>
                      <span className="hidden text-[11px] text-[var(--faint)] md:inline">单击选中 · 双击启动</span>
                      <button type="button" onClick={() => launchApp(selectedApp)}
                        className="ml-auto inline-flex items-center gap-1.5 rounded border border-[#2f74d1] bg-[#2563b8] px-3 py-[6px] text-[12.5px] font-semibold text-white transition-colors hover:bg-[#2b6fc9]">
                        <Play size={14} /> {launchLabel}
                      </button>
                    </div>
                  </>
                )}
              </div>
            )}
          </section>

          {/* 窗口管理 */}
          <div className="flex flex-wrap items-center gap-2 px-3 pt-2.5 pb-2">
            <h2 className="mr-1 text-[14px] font-semibold">投屏窗口管理</h2>
            <span className="text-[12px] text-[var(--muted)]">{runningCount} 个运行中 · 共 {cards.length} 个窗口</span>
            <span className="hidden text-[10.5px] text-[var(--faint)] xl:inline">卡片只显示图标与状态，不渲染画面</span>
            <div className="ml-auto flex flex-wrap gap-2">
              <Btn variant="primary" onClick={newDefault} title="1920×1080 / 240dpi / 60fps / 8M / h264，无边框弹出">
                <Plus size={14} /> 新建虚拟屏（默认参数）
              </Btn>
              <Btn onClick={newCustom} title="使用右侧「参数设置」中的当前参数">
                <Plus size={14} /> 新建虚拟屏（自定义参数）
              </Btn>
            </div>
          </div>

          <div className="space-y-2 px-3 pb-3">
            {cards.length === 0 && (
              <div className="rounded border border-dashed border-[var(--border)] px-4 py-8 text-center text-[13px] text-[var(--muted)]">
                没有窗口。选中上方 App 启动，或点「新建虚拟屏」。
              </div>
            )}
            {cards.map((c) => {
              const running = c.status === "running";
              return (
                <article key={c.id}
                  className={`rounded-md border bg-[var(--panel)] ${running ? "border-[var(--border)]" : "border-[var(--border-soft)] opacity-90"}`}>
                  <div className="flex items-start gap-2.5 px-3 pt-2.5">
                    {c.appName ? (
                      <AppIcon name={c.appName} color={c.color} size={44} />
                    ) : (
                      <span className={`grid h-11 w-11 shrink-0 place-items-center rounded-[11px] border ${
                        c.kind === "main"
                          ? "border-[var(--accent)]/50 bg-[var(--accent-dim)]/50 text-[#9cc4f5]"
                          : "border-[var(--border)] bg-[var(--panel-3)] text-[var(--muted)]"}`}>
                        {c.kind === "main" ? <MonitorSmartphone size={22} /> : <Monitor size={22} />}
                      </span>
                    )}
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                        <h3 className="min-w-0 text-[13.5px] font-semibold [overflow-wrap:anywhere]">{c.title}</h3>
                        <span className={`inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-[1px] text-[11px] ${
                          running ? "bg-[#1c2b23] text-[#8fd6ae]" : "bg-[#2a2e36] text-[var(--muted)]"}`}>
                          <span className={`h-[6px] w-[6px] rounded-full ${running ? "dot-live bg-[var(--green)]" : "bg-[#5b6472]"}`} />
                          {running ? "运行中" : "已停止"}
                        </span>
                        {c.kind === "virtual" && (
                          <span className={`inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-[1px] text-[11px] ${
                            c.borderless ? "bg-[#2b2440] text-[#c4b5fd]" : "bg-[#2a2e36] text-[var(--muted)]"}`}>
                            <PictureInPicture2 size={11} /> {c.borderless ? "无边框" : "有边框"}
                          </span>
                        )}
                        {c.pinned && (
                          <span className="inline-flex shrink-0 items-center gap-1 rounded-full bg-[var(--accent-dim)] px-2 py-[1px] text-[11px] text-[#bcd8ff]">
                            <Pin size={11} /> 已置顶
                          </span>
                        )}
                        <span className="mono ml-auto shrink-0 text-[11.5px] text-[var(--faint)]">
                          {running && c.pid ? `PID ${c.pid}` : "PID —"}
                        </span>
                      </div>
                      <p className="mono mt-[3px] truncate text-[11px] text-[var(--muted)]" title={`${c.pkg ?? ""} ${c.deviceName} ${c.serial}`}>
                        {c.pkg ? <>{c.pkg} · </> : null}
                        {c.deviceName}（{c.serial}）
                        {c.kind === "virtual"
                          ? <> · --new-display={c.resW}x{c.resH}/{c.dpi}</>
                          : <> · 主镜像</>}
                      </p>
                    </div>
                  </div>

                  <div className="px-3 pt-2 pb-2.5">
                    <dl className="mono grid grid-cols-2 gap-x-3 gap-y-1 text-[11.5px] sm:grid-cols-4">
                      <div><dt className="text-[var(--faint)]">弹出位置 x / y</dt><dd>{c.x} , {c.y}</dd></div>
                      <div><dt className="text-[var(--faint)]">窗口 w × h</dt><dd>{c.w} × {c.h}</dd></div>
                      <div><dt className="text-[var(--faint)]">分辨率 / DPI</dt><dd>{c.resW}×{c.resH} / {c.dpi}</dd></div>
                      <div><dt className="text-[var(--faint)]">帧率 / 码率</dt><dd>{c.fps}fps · {c.bitrate}M · {c.codec}</dd></div>
                    </dl>
                    <p className="mono mt-2 truncate rounded bg-[var(--inset)] px-2 py-1 text-[10.5px] text-[var(--muted)]"
                      title={commandFor(c, c.kind, { pkg: c.pkg, borderless: c.borderless, serial: c.serial })}>
                      $ {commandFor(c, c.kind, { pkg: c.pkg, borderless: c.borderless, serial: c.serial })}
                    </p>

                    <div className="mt-2 flex flex-wrap items-center gap-2">
                      <Volume2 size={14} className={locked ? "text-[var(--faint)]" : "text-[var(--muted)]"} />
                      <span className="text-[12px] text-[var(--muted)]">窗口音量</span>
                      <input type="range" min={0} max={100} value={c.volume} disabled={locked}
                        aria-label={`${c.title} 音量`}
                        onChange={(e) => onCardVol(c.id, Number(e.target.value))}
                        className="w-28 sm:w-36" />
                      <span className="mono w-7 text-[12.5px] font-semibold">{c.volume}</span>
                      {locked && (
                        <span className="inline-flex items-center gap-1 rounded bg-[var(--accent-dim)] px-1.5 py-[1px] text-[10.5px] text-[#bcd8ff]">
                          <Lock size={10} /> 已锁定 · 跟随全局
                        </span>
                      )}
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5 border-t border-[var(--border-soft)] px-3 py-2">
                    {c.kind === "virtual" && running && (
                      <Btn variant="active" onClick={() => popupForCard(c)} title="在 Windows 中弹出无边框窗口">
                        <PictureInPicture2 size={13} /> 弹出无边框窗口
                      </Btn>
                    )}
                    <Btn variant={c.pinned ? "active" : "default"} onClick={() => togglePin(c)}>
                      <Pin size={13} /> {c.pinned ? "取消置顶" : "置顶"}
                    </Btn>
                    {running ? (
                      <Btn variant="danger" onClick={() => stopCard(c)}><Square size={12} /> 停止</Btn>
                    ) : (
                      <Btn variant="primary" onClick={() => startCard(c)}><Play size={13} /> 启动</Btn>
                    )}
                    <Btn onClick={() => restartCard(c)}><RotateCw size={13} /> 重启</Btn>
                    <span className="mx-1 hidden h-5 w-px bg-[var(--border-soft)] sm:block" />
                    <Btn variant="ghost" onClick={() => copyCard(c)} title="用这张卡片的参数再开一个虚拟屏">
                      <Copy size={13} /> 复制参数新建
                    </Btn>
                    <Btn variant="ghost" onClick={() => deleteCard(c)} className="ml-auto hover:!bg-[#3a2326] hover:!text-[#f0a3a3]">
                      <Trash2 size={13} /> 删除
                    </Btn>
                  </div>
                </article>
              );
            })}
          </div>
        </main>

        {/* ----- 右侧栏：参数设置（紧凑） ----- */}
        <aside className="border-t border-[var(--border)] bg-[var(--panel)] lg:min-h-0 lg:overflow-y-auto lg:border-t-0 lg:border-l">
          <SectionTitle right={
            <div className="flex gap-1">
              {PRESETS.map((pr) => (
                <button key={pr.name} type="button" onClick={() => applyPreset(pr.name, pr.p)}
                  className={`rounded border px-2 py-[2px] text-[11.5px] transition-colors ${
                    activePreset === pr.name
                      ? "border-[var(--accent)] bg-[var(--accent-dim)] font-semibold text-[#bcd8ff]"
                      : "border-[var(--border)] bg-[var(--panel-2)] text-[var(--muted)] hover:text-[var(--text)]"}`}>
                  {pr.name}
                </button>
              ))}
            </div>
          }>参数设置</SectionTitle>

          <div className="space-y-2.5 px-3 pb-3">
            {/* 无边框弹出窗口 */}
            <div className="rounded border border-[#3a3358] bg-[#1d1a2b] px-1.5 py-1">
              <div className="flex items-center gap-1.5 px-1.5 pt-1 pb-0.5 text-[11px] font-semibold tracking-wide text-[#c4b5fd]">
                <PictureInPicture2 size={12} /> 弹出窗口（Windows）
              </div>
              <Toggle label="无边框窗口" mono="--window-borderless" on={params.borderless}
                onChange={(v) => { setParams({ ...params, borderless: v }); log("info", v ? "无边框窗口已开启：new-display 以无边框窗口弹出" : "无边框窗口已关闭：弹出窗口带 Windows 标题栏"); }} />
              <Toggle label="悬浮工具条" mono="鼠标移入才显示" on={params.floatingToolbar}
                onChange={(v) => setParams({ ...params, floatingToolbar: v })} />
              <Toggle label="记住弹出位置" mono="保存窗口 x / y" on={params.rememberPos}
                onChange={(v) => { setParams({ ...params, rememberPos: v }); log("info", v ? "记住弹出位置已开启" : "记住弹出位置已关闭，新窗口级联排列"); }} />
            </div>

            <div className="grid grid-cols-[1fr_auto_1fr] items-end gap-1.5">
              <Field label="分辨率 · 宽">
                <input type="number" value={params.resW} min={320} max={7680} step={10}
                  onChange={(e) => setParams({ ...params, resW: Number(e.target.value) || 0 })}
                  className="mono w-full px-2 py-[5px] text-[12.5px]" />
              </Field>
              <span className="pb-[7px] text-[var(--faint)]">×</span>
              <Field label="高">
                <input type="number" value={params.resH} min={240} max={4320} step={10}
                  onChange={(e) => setParams({ ...params, resH: Number(e.target.value) || 0 })}
                  className="mono w-full px-2 py-[5px] text-[12.5px]" />
              </Field>
            </div>

            <div className="grid grid-cols-3 gap-2">
              <Field label="DPI">
                <select value={params.dpi} onChange={(e) => setParams({ ...params, dpi: Number(e.target.value) })}
                  className="mono w-full px-1.5 py-[5px] text-[12.5px]">
                  {[120, 160, 200, 240, 280, 320, 360, 420, 480].map((d) => <option key={d} value={d}>{d}</option>)}
                </select>
              </Field>
              <Field label="帧率 fps">
                <select value={params.fps} onChange={(e) => setParams({ ...params, fps: Number(e.target.value) })}
                  className="mono w-full px-1.5 py-[5px] text-[12.5px]">
                  {[15, 24, 30, 60, 90, 120].map((f) => <option key={f} value={f}>{f}</option>)}
                </select>
              </Field>
              <Field label="码率 Mbps">
                <select value={params.bitrate} onChange={(e) => setParams({ ...params, bitrate: Number(e.target.value) })}
                  className="mono w-full px-1.5 py-[5px] text-[12.5px]">
                  {[1, 2, 4, 6, 8, 12, 16, 24, 40].map((b) => <option key={b} value={b}>{b}M</option>)}
                </select>
              </Field>
            </div>

            <Field label="视频编码 --video-codec">
              <div className="grid grid-cols-3 rounded border border-[var(--border)] bg-[var(--inset)] p-[3px]">
                {["h264", "h265", "av1"].map((codec) => (
                  <button key={codec} type="button" aria-pressed={params.codec === codec}
                    onClick={() => setParams({ ...params, codec })}
                    className={`mono rounded-[3px] py-1 text-[12px] transition-colors ${
                      params.codec === codec ? "bg-[#2b303a] font-semibold text-white" : "text-[var(--muted)] hover:text-[var(--text)]"}`}>
                    {codec}
                  </button>
                ))}
              </div>
            </Field>

            <div className="grid grid-cols-2 items-end gap-2">
              <Toggle label="音频转发" mono={params.audio ? "--audio" : "--no-audio"}
                on={params.audio} onChange={(v) => setParams({ ...params, audio: v })} />
              <Field label="音频编码">
                <select value={params.audioCodec} disabled={!params.audio}
                  onChange={(e) => setParams({ ...params, audioCodec: e.target.value })}
                  className="mono w-full px-1.5 py-[5px] text-[12.5px] disabled:opacity-40">
                  {["opus", "aac", "flac", "raw"].map((a) => <option key={a} value={a}>{a}</option>)}
                </select>
              </Field>
            </div>

            <Field label="窗口标题 --window-title">
              <input type="text" value={params.title}
                onChange={(e) => setParams({ ...params, title: e.target.value })}
                className="w-full px-2 py-[5px] text-[12.5px]" placeholder="虚拟屏" />
            </Field>

            <div className="rounded border border-[var(--border-soft)] bg-[var(--panel-3)] px-1.5 py-1">
              <Toggle label="保持唤醒" mono="--stay-awake" on={params.stayAwake}
                onChange={(v) => setParams({ ...params, stayAwake: v })} />
              <Toggle label="息屏投屏" mono="--turn-screen-off" on={params.turnScreenOff}
                onChange={(v) => setParams({ ...params, turnScreenOff: v })} />
              <Toggle label="全屏启动" mono="--fullscreen" on={params.fullscreen}
                onChange={(v) => setParams({ ...params, fullscreen: v })} />
              <Toggle label="窗口置顶" mono="--always-on-top" on={params.alwaysOnTop}
                onChange={(v) => setParams({ ...params, alwaysOnTop: v })} />
              <Toggle label="只看不控" mono="--no-control" on={params.noControl}
                onChange={(v) => setParams({ ...params, noControl: v })} />
            </div>

            <div>
              <div className="mb-1 text-[11.5px] text-[var(--muted)]">启动命令预览（含已选 App）</div>
              <p className="mono rounded border border-[var(--border-soft)] bg-[var(--inset)] px-2 py-1.5 text-[10.5px] leading-[1.55] break-all text-[#a9c6ea]">
                {previewCmd}
              </p>
            </div>

            <button type="button" onClick={() => addVirtual(params, "右侧参数")}
              className="flex w-full items-center justify-center gap-2 rounded border border-[#2f74d1] bg-[#2563b8] px-3 py-2 text-[13px] font-semibold text-white transition-colors hover:bg-[#2b6fc9]">
              <Play size={15} /> 用此参数启动
            </button>
          </div>
        </aside>
      </div>

      {/* ===== 底部状态栏 / 日志（矮，可折叠） ===== */}
      <footer className="shrink-0 border-t border-[var(--border)] bg-[var(--titlebar)]">
        {logOpen && (
          <div className="max-h-24 overflow-y-auto border-b border-[var(--border-soft)] bg-[#101216] px-3 py-1.5">
            {logs.map((l) => (
              <div key={l.id} className="mono flex gap-2 py-[1px] text-[11.5px] leading-[1.45]">
                <span className="shrink-0 text-[var(--faint)]">[{l.time}]</span>
                <span className="mt-[3px] shrink-0">
                  {l.level === "ok" && <CheckCircle2 size={12} className="text-[var(--green)]" />}
                  {l.level === "warn" && <CircleAlert size={12} className="text-[var(--amber)]" />}
                  {l.level === "err" && <XCircle size={12} className="text-[var(--red)]" />}
                  {l.level === "cmd" && <Terminal size={12} className="text-[var(--accent)]" />}
                  {l.level === "info" && <Info size={12} className="text-[var(--faint)]" />}
                </span>
                <span className={`min-w-0 break-all ${
                  l.level === "cmd" ? "text-[#a9c6ea]" :
                  l.level === "ok" ? "text-[#8fd6ae]" :
                  l.level === "warn" ? "text-[#e8c98a]" :
                  l.level === "err" ? "text-[#f0a3a3]" : "text-[var(--muted)]"}`}>
                  {l.text}
                </span>
              </div>
            ))}
          </div>
        )}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-[5px] text-[12px]">
          <span className="inline-flex min-w-0 items-center gap-1.5">
            <span className={`h-2 w-2 shrink-0 rounded-full ${connected ? "dot-live bg-[var(--green)]" : "bg-[var(--red)]"}`} />
            <span className="truncate">{statusText}</span>
          </span>
          <span className="hidden text-[var(--faint)] sm:inline">|</span>
          <span className="text-[var(--muted)]">{runningCount} 个窗口运行中</span>
          <span className="hidden text-[var(--muted)] md:inline">全局音量 {globalVol}{locked ? " 🔒" : ""}</span>
          <span className="hidden text-[10.5px] text-[var(--faint)] lg:inline">无实时预览，降低 GPU 消耗</span>
          <span className="mono hidden text-[11px] text-[var(--faint)] xl:inline">adb 35.0.2 · scrcpy 2.7 · GPUI 0.2</span>
          <div className="ml-auto flex items-center gap-1">
            <Btn variant="ghost" onClick={() => { setLogs([]); }} title="清空日志">
              <Eraser size={13} /> 清空
            </Btn>
            <Btn variant="ghost" onClick={() => setLogOpen(!logOpen)} aria-expanded={logOpen}>
              <Terminal size={13} /> 日志 ({logs.length})
              {logOpen ? <ChevronDown size={14} /> : <ChevronUp size={14} />}
            </Btn>
          </div>
        </div>
      </footer>

      {/* ===== 无边框弹出窗口（模拟 Windows 中的 scrcpy new-display 窗口） ===== */}
      {popups.map((p) => {
        const toolbar = (
          <div
            onPointerDown={(e) => onPopupPointerDown(e, p)}
            className={`flex cursor-move touch-none items-center gap-1.5 px-2 py-1.5 select-none ${
              p.borderless
                ? params.floatingToolbar
                  ? "absolute inset-x-0 top-0 z-10 bg-gradient-to-b from-black/70 to-transparent opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-within:opacity-100"
                  : "absolute inset-x-0 top-0 z-10 bg-black/55"
                : "border-b border-[var(--border)] bg-[var(--titlebar)]"
            }`}>
            <AppIcon name={p.title} color={p.color} size={18} />
            <span className="min-w-0 flex-1 truncate text-[12px] font-medium text-white [text-shadow:0_1px_2px_rgba(0,0,0,.8)]">
              {p.title}
              {p.pkg && <span className="mono ml-1.5 text-[10px] font-normal text-white/60">{p.pkg}</span>}
            </span>
            <button type="button" onClick={() => pinPopup(p)} aria-pressed={p.pinned}
              title={p.pinned ? "取消置顶" : "置顶"}
              className={`grid h-6 w-6 shrink-0 place-items-center rounded transition-colors ${
                p.pinned ? "bg-[#2563b8] text-white" : "text-white/80 hover:bg-white/15 hover:text-white"}`}>
              <Pin size={13} />
            </button>
            <button type="button" onClick={() => minimizePopup(p)} title="最小化"
              className="grid h-6 w-6 shrink-0 place-items-center rounded text-white/80 transition-colors hover:bg-white/15 hover:text-white">
              <Minus size={14} />
            </button>
            <button type="button" onClick={() => closePopup(p)} title="关闭（停止该 scrcpy 进程）"
              className="grid h-6 w-6 shrink-0 place-items-center rounded text-white/80 transition-colors hover:bg-[#c42b1c] hover:text-white">
              <X size={14} />
            </button>
          </div>
        );

        if (p.minimized) {
          return (
            <div key={p.id}
              className="group fixed flex max-w-[calc(100vw-16px)] items-center gap-2 rounded border border-[var(--border)] bg-[var(--titlebar)] py-1.5 pr-1.5 pl-2 shadow-[0_8px_28px_rgba(0,0,0,.6)]"
              style={{ left: Math.min(p.x, 9999), top: p.y, zIndex: p.z, width: 232 }}>
              <AppIcon name={p.title} color={p.color} size={20} />
              <span className="min-w-0 flex-1 truncate text-[12px]">{p.title}（已最小化）</span>
              <button type="button" onClick={() => restorePopup(p)} title="还原窗口"
                className="shrink-0 rounded border border-[var(--border)] bg-[var(--panel-2)] px-2 py-[2px] text-[11.5px] hover:bg-[#2b303a]">
                还原
              </button>
              <button type="button" onClick={() => closePopup(p)} title="关闭"
                className="grid h-6 w-6 shrink-0 place-items-center rounded text-[var(--muted)] hover:bg-[#c42b1c] hover:text-white">
                <X size={13} />
              </button>
            </div>
          );
        }

        return (
          <div key={p.id} role="dialog" aria-label={`${p.title} 无边框投屏窗口模拟`}
            className={`group fixed overflow-hidden bg-[#101318] ${
              p.borderless
                ? "rounded-[3px] border border-white/25 shadow-[0_18px_50px_rgba(0,0,0,.75),0_0_0_1px_rgba(0,0,0,.6)]"
                : "rounded-md border border-[var(--border)] shadow-[0_18px_50px_rgba(0,0,0,.75)]"
            }`}
            style={{
              left: p.x, top: p.y, zIndex: p.z,
              width: p.w, maxWidth: "calc(100vw - 16px)",
            }}
            onPointerDown={() => setPopups((ps) => ps.map((x) => (x.id === p.id ? { ...x, z: ++zRef.current } : x)))}>
            {!p.borderless && toolbar}
            <div
              onPointerDown={(e) => onPopupPointerDown(e, p)}
              className="relative grid cursor-move touch-none place-items-center select-none"
              style={{
                height: p.h, maxHeight: "calc(100dvh - 120px)",
                background: "radial-gradient(120% 120% at 50% 0%, #232936 0%, #14171d 60%, #101216 100%)",
              }}>
              {p.borderless && toolbar}
              <div className="px-4 text-center">
                <div className="flex justify-center">
                  {p.pkg
                    ? <AppIcon name={p.title} color={p.color} size={84} />
                    : (
                      <span className="grid h-[84px] w-[84px] place-items-center rounded-[20px] border border-[var(--border)] bg-[var(--panel-3)] text-[var(--muted)]">
                        <Monitor size={40} />
                      </span>
                    )}
                </div>
                <div className="mt-3 text-[16px] font-semibold [overflow-wrap:anywhere]">{p.title}</div>
                {p.pkg && <div className="mono mt-0.5 text-[11px] break-all text-[var(--muted)]">{p.pkg}</div>}
                <div className="mt-2 inline-block rounded-full border border-[#3a3358] bg-[#1d1a2b] px-2.5 py-[2px] text-[11px] text-[#c4b5fd]">
                  {p.borderless ? "无边框投屏窗口模拟" : "投屏窗口模拟（有边框）"}
                </div>
                <div className="mono mt-2 text-[10.5px] text-[var(--faint)]">
                  {p.resLabel} · 弹出位置 ({Math.round(p.x)}, {Math.round(p.y)})
                  {p.pinned ? " · 已置顶" : ""}
                </div>
                <div className="mt-1 text-[10.5px] text-[var(--faint)]">
                  仅显示 App 图标，无实时预览，降低 GPU 消耗 · 拖动窗口移动
                  {p.borderless && params.floatingToolbar ? " · 鼠标移入显示工具条" : ""}
                </div>
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
}
