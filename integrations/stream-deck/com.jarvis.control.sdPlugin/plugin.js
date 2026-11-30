/*
 * Stream Deck plugin for J.A.R.V.I.S.
 *
 * No external dependencies: the plugin talks to the Stream Deck app over a
 * hand-rolled WebSocket and draws every key as an SVG data URI, so templates,
 * colours and the animated arc reactor can all be generated at runtime.
 */
"use strict";

const net = require("net");
const http = require("http");
const https = require("https");
const crypto = require("crypto");

const DEFAULT_BASE = "http://127.0.0.1:47822";
const REFRESH_MS = 2000;
const ANIM_MS = 90;

/** Key colours, mirroring the HUD ring (features/hud/states.ts). */
const STATE_META = {
  idle: { color: "#00e5ff", spin: 14, label: "STANDBY" },
  listening: { color: "#34d399", spin: 5, label: "LISTEN" },
  thinking: { color: "#fbbf24", spin: 2.4, label: "THINK" },
  speaking: { color: "#7cf9ff", spin: 8, label: "SPEAK" },
  offline: { color: "#64748b", spin: 20, label: "OFFLINE" },
};

const ACTIONS = {
  "com.jarvis.control.mute": {
    action: "toggle_mute",
    label: "MUTE",
    icon: "volume-x",
    accent: "#ff5c7a",
  },
  "com.jarvis.control.handsfree": {
    action: "toggle_hands_free",
    label: "HANDS",
    icon: "radio",
    accent: "#00e5ff",
  },
  "com.jarvis.control.voice": {
    action: "voice_toggle",
    label: "VOICE",
    icon: "mic",
    accent: "#34d399",
  },
  "com.jarvis.control.hud": {
    action: "toggle_hud",
    label: "HUD",
    icon: "monitor",
    accent: "#c084fc",
  },
  "com.jarvis.control.main": {
    action: "toggle_main",
    label: "MAIN",
    icon: "maximize",
    accent: "#fbbf24",
  },
  "com.jarvis.control.custom": {
    action: null,
    label: "JARVIS",
    icon: "bolt",
    accent: "#94a3b8",
  },
  "com.jarvis.control.reactor": {
    action: "voice_toggle",
    label: "JARVIS",
    icon: "reactor",
    accent: "#00e5ff",
    template: "arc",
  },
};

/** Colour used when a toggle is OFF (grey, muted). */
const OFF_ACCENT = "#64748b";

/**
 * Per-action ON/OFF appearance for the icon template.
 * `read` decides whether the action is currently ON, then the matching style
 * drives the accent colour, the icon and whether the key is drawn dimmed.
 * MUTE/VOICE communicate their state through colour instead of grey.
 */
const STATE_STYLE = {
  "com.jarvis.control.mute": {
    read: (status) => Boolean(status.muted),
    on: { accent: "#ff5c7a", icon: "volume-x", dim: false },
    off: { accent: "#34d399", icon: "volume", dim: false },
  },
  "com.jarvis.control.handsfree": {
    read: (status) => Boolean(status.handsFree),
    on: { accent: "#00e5ff", icon: "radio", dim: false },
    off: { accent: OFF_ACCENT, icon: "radio", dim: true },
  },
  "com.jarvis.control.voice": {
    read: (status) => Boolean(status.listening),
    on: { accent: "#34d399", icon: "mic", dim: false },
    off: { accent: "#00e5ff", icon: "mic", dim: false },
  },
  "com.jarvis.control.hud": {
    read: (status) => Boolean(status.hudVisible),
    on: { accent: "#c084fc", icon: "monitor", dim: false },
    off: { accent: OFF_ACCENT, icon: "monitor", dim: true },
  },
  "com.jarvis.control.main": {
    read: (status) => Boolean(status.mainVisible),
    on: { accent: "#fbbf24", icon: "maximize", dim: false },
    off: { accent: OFF_ACCENT, icon: "maximize", dim: true },
  },
};

function stateStyleFor(uuid, status) {
  const config = STATE_STYLE[uuid];
  if (!config || !status || status.ok === false) return null;
  const on = config.read(status);
  const style = on ? config.on : config.off;
  return { on, accent: style.accent, icon: style.icon, dim: style.dim };
}

/* ------------------------------------------------------------------ */
/* Minimal WebSocket client (RFC 6455, client -> server frames masked) */
/* ------------------------------------------------------------------ */

let socket = null;
let refreshTimer = null;
let animTimer = null;
let globalSettings = { baseUrl: DEFAULT_BASE, token: "" };
const keys = new Map();
let latestStatus = {
  ok: true,
  voiceState: "idle",
  muted: false,
  handsFree: false,
  listening: false,
  hudVisible: false,
  mainVisible: false,
};

function connectWebSocket(port, onOpen, onMessage, onClose) {
  const key = crypto.randomBytes(16).toString("base64");
  const client = net.connect(port, "127.0.0.1", () => {
    client.write(
      "GET / HTTP/1.1\r\n" +
        "Host: 127.0.0.1:" + port + "\r\n" +
        "Upgrade: websocket\r\n" +
        "Connection: Upgrade\r\n" +
        "Sec-WebSocket-Key: " + key + "\r\n" +
        "Sec-WebSocket-Version: 13\r\n\r\n",
    );
  });

  let buffer = Buffer.alloc(0);
  let upgraded = false;
  let fragments = [];

  function frame(opcode, data) {
    const payload = Buffer.isBuffer(data)
      ? data
      : Buffer.from(String(data), "utf8");
    const mask = crypto.randomBytes(4);
    const length = payload.length;
    let header;
    if (length < 126) {
      header = Buffer.alloc(2);
      header[1] = 0x80 | length;
    } else if (length < 65536) {
      header = Buffer.alloc(4);
      header[1] = 0x80 | 126;
      header.writeUInt16BE(length, 2);
    } else {
      header = Buffer.alloc(10);
      header[1] = 0x80 | 127;
      header.writeBigUInt64BE(BigInt(length), 2);
    }
    header[0] = 0x80 | opcode;
    const masked = Buffer.alloc(length);
    for (let i = 0; i < length; i += 1) masked[i] = payload[i] ^ mask[i % 4];
    return Buffer.concat([header, mask, masked]);
  }

  function parse() {
    for (;;) {
      if (buffer.length < 2) return;
      const first = buffer[0];
      const second = buffer[1];
      const fin = (first & 0x80) !== 0;
      const opcode = first & 0x0f;
      const masked = (second & 0x80) !== 0;
      let length = second & 0x7f;
      let offset = 2;
      if (length === 126) {
        if (buffer.length < 4) return;
        length = buffer.readUInt16BE(2);
        offset = 4;
      } else if (length === 127) {
        if (buffer.length < 10) return;
        length = Number(buffer.readBigUInt64BE(2));
        offset = 10;
      }
      let mask = null;
      if (masked) {
        if (buffer.length < offset + 4) return;
        mask = buffer.slice(offset, offset + 4);
        offset += 4;
      }
      if (buffer.length < offset + length) return;
      let payload = buffer.slice(offset, offset + length);
      if (mask) {
        const unmasked = Buffer.alloc(length);
        for (let i = 0; i < length; i += 1) {
          unmasked[i] = payload[i] ^ mask[i % 4];
        }
        payload = unmasked;
      }
      buffer = buffer.slice(offset + length);

      if (opcode === 0x8) {
        client.end();
        return;
      }
      if (opcode === 0x9) {
        client.write(frame(0xa, payload));
        continue;
      }
      if (opcode === 0xa) continue;
      if (opcode === 0x0) {
        fragments.push(payload);
        if (!fin) continue;
        payload = Buffer.concat(fragments);
        fragments = [];
      } else if ((opcode === 0x1 || opcode === 0x2) && !fin) {
        fragments = [payload];
        continue;
      }
      try {
        onMessage(JSON.parse(payload.toString("utf8")));
      } catch {
        /* ignore malformed frames */
      }
    }
  }

  client.on("data", (chunk) => {
    buffer = Buffer.concat([buffer, chunk]);
    if (!upgraded) {
      const end = buffer.indexOf("\r\n\r\n");
      if (end === -1) return;
      const head = buffer.slice(0, end).toString("utf8").split("\r\n");
      buffer = buffer.slice(end + 4);
      if (!/^HTTP\/1\.1 101/.test(head[0])) {
        client.destroy();
        return;
      }
      upgraded = true;
      onOpen();
    }
    parse();
  });

  client.on("error", () => {});
  client.on("close", () => {
    socket = null;
    if (onClose) onClose();
  });

  return {
    send(payload) {
      if (!client.destroyed) client.write(frame(0x1, JSON.stringify(payload)));
    },
  };
}

/* ------------------------------------------------------------------ */
/* J.A.R.V.I.S. control API                                            */
/* ------------------------------------------------------------------ */

function baseUrl() {
  return (globalSettings.baseUrl || DEFAULT_BASE).replace(/\/+$/, "");
}

function request(path) {
  return new Promise((resolve) => {
    const url = baseUrl() + path;
    const lib = url.startsWith("https:") ? https : http;
    const headers = {};
    if (globalSettings.token) headers["X-Jarvis-Token"] = globalSettings.token;
    const req = lib.request(
      url,
      { method: "GET", headers, timeout: 2000 },
      (res) => {
        let body = "";
        res.setEncoding("utf8");
        res.on("data", (chunk) => {
          body += chunk;
        });
        res.on("end", () => {
          try {
            resolve(JSON.parse(body));
          } catch {
            resolve({ ok: false });
          }
        });
      },
    );
    req.on("timeout", () => {
      req.destroy();
      resolve({ ok: false });
    });
    req.on("error", () => resolve({ ok: false }));
    req.end();
  });
}

function callAction(name) {
  return request("/action/" + encodeURIComponent(name));
}

/* ------------------------------------------------------------------ */
/* Colour helpers                                                      */
/* ------------------------------------------------------------------ */

function normalizeHex(value, fallback) {
  const trimmed = String(value || "").trim();
  if (/^#[0-9a-fA-F]{6}$/.test(trimmed)) return trimmed.toLowerCase();
  if (/^#[0-9a-fA-F]{3}$/.test(trimmed)) {
    return (
      "#" +
      trimmed
        .slice(1)
        .split("")
        .map((char) => char + char)
        .join("")
    ).toLowerCase();
  }
  return fallback;
}

function hexToRgb(hex) {
  const value = normalizeHex(hex, "#000000").slice(1);
  return {
    r: parseInt(value.slice(0, 2), 16),
    g: parseInt(value.slice(2, 4), 16),
    b: parseInt(value.slice(4, 6), 16),
  };
}

function shade(hex, amount) {
  const { r, g, b } = hexToRgb(hex);
  const adjust = (channel) =>
    Math.max(0, Math.min(255, Math.round(channel + amount * 2.55)));
  return `rgb(${adjust(r)}, ${adjust(g)}, ${adjust(b)})`;
}

function withAlpha(hex, alpha) {
  const { r, g, b } = hexToRgb(hex);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

/** Blend two hex colours, returning a hex string (t=0 -> a, t=1 -> b). */
function mixHex(hexA, hexB, t) {
  const a = hexToRgb(hexA);
  const b = hexToRgb(hexB);
  const mix = (x, y) =>
    Math.max(0, Math.min(255, Math.round(x + (y - x) * t)));
  const toHex = (value) => value.toString(16).padStart(2, "0");
  return `#${toHex(mix(a.r, b.r))}${toHex(mix(a.g, b.g))}${toHex(mix(a.b, b.b))}`;
}

function escapeXml(text) {
  return String(text)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

/* ------------------------------------------------------------------ */
/* Vector icons (24x24, stroke based)                                  */
/* ------------------------------------------------------------------ */

const ICONS = {
  "volume-x":
    '<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/>' +
    '<line x1="23" y1="9" x2="17" y2="15"/>' +
    '<line x1="17" y1="9" x2="23" y2="15"/>',
  volume:
    '<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/>' +
    '<path d="M15.5 8.5a5 5 0 0 1 0 7"/>' +
    '<path d="M19 5a10 10 0 0 1 0 14"/>',
  mic:
    '<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3z"/>' +
    '<path d="M19 10v2a7 7 0 0 1-14 0v-2"/>' +
    '<line x1="12" y1="21" x2="12" y2="23"/>' +
    '<line x1="8" y1="23" x2="16" y2="23"/>',
  radio:
    '<circle cx="12" cy="12" r="2"/>' +
    '<path d="M16.2 7.8a6 6 0 0 1 0 8.4"/>' +
    '<path d="M7.8 16.2a6 6 0 0 1 0-8.4"/>' +
    '<path d="M19.1 4.9a10 10 0 0 1 0 14.2"/>' +
    '<path d="M4.9 19.1a10 10 0 0 1 0-14.2"/>',
  monitor:
    '<rect x="2" y="3" width="20" height="14" rx="2"/>' +
    '<line x1="8" y1="21" x2="16" y2="21"/>' +
    '<line x1="12" y1="17" x2="12" y2="21"/>',
  maximize:
    '<path d="M8 3H5a2 2 0 0 0-2 2v3"/>' +
    '<path d="M16 3h3a2 2 0 0 1 2 2v3"/>' +
    '<path d="M16 21h3a2 2 0 0 0 2-2v-3"/>' +
    '<path d="M8 21H5a2 2 0 0 1-2-2v-3"/>',
  bolt: '<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/>',
  reactor:
    '<circle cx="12" cy="12" r="3"/>' +
    '<circle cx="12" cy="12" r="7"/>' +
    '<circle cx="12" cy="12" r="10"/>',
  power:
    '<path d="M18.4 6.6a9 9 0 1 1-12.8 0"/>' +
    '<line x1="12" y1="2" x2="12" y2="12"/>',
  none: "",
};

function iconMarkup(name) {
  return ICONS[name] ?? ICONS.bolt;
}

/* ------------------------------------------------------------------ */
/* Key rendering                                                       */
/* ------------------------------------------------------------------ */

function settingsFor(uuid, stored) {
  const def = ACTIONS[uuid] || {};
  const template = stored.template || def.template || "icon";
  return {
    template,
    background: normalizeHex(stored.background, "#0b141d"),
    accent: normalizeHex(stored.accent, def.accent || "#00e5ff"),
    icon: stored.icon || def.icon || "bolt",
    label: typeof stored.label === "string" ? stored.label.trim() : "",
    showLabel:
      typeof stored.showLabel === "boolean"
        ? stored.showLabel
        : template !== "arc",
    stateColors:
      typeof stored.stateColors === "boolean" ? stored.stateColors : true,
    action: stored.action || def.action || "",
  };
}

function deriveView(uuid, status) {
  const def = ACTIONS[uuid] || {};
  if (!status || status.ok === false) {
    const offline = STATE_META.offline;
    return {
      state: "offline",
      stateColor: offline.color,
      text: `${def.label || "JARVIS"} ${offline.label}`,
      stateStyle: null,
    };
  }
  const state = STATE_META[status.voiceState] ? status.voiceState : "idle";
  const stateColor = STATE_META[state].color;
  const stateStyle = stateStyleFor(uuid, status);
  let text;
  switch (uuid) {
    case "com.jarvis.control.mute":
      text = `MUTE ${status.muted ? "ON" : "OFF"}`;
      break;
    case "com.jarvis.control.handsfree":
      text = `HANDS ${status.handsFree ? "ON" : "OFF"}`;
      break;
    case "com.jarvis.control.voice":
      text = status.listening ? "VOICE LISTEN" : "VOICE READY";
      break;
    case "com.jarvis.control.hud":
      text = `HUD ${status.hudVisible ? "ON" : "OFF"}`;
      break;
    case "com.jarvis.control.main":
      text = `MAIN ${status.mainVisible ? "ON" : "OFF"}`;
      break;
    case "com.jarvis.control.reactor":
      text = `JARVIS ${STATE_META[state].label}`;
      break;
    default:
      text = def.label || "JARVIS";
  }
  return { state, stateColor, text, stateStyle };
}

function iconSvg({
  icon,
  accent,
  background,
  text,
  stateColor,
  showLabel,
  dim,
}) {
  // ON: accent-tinted panel and bright icon. OFF: dimmed slate panel.
  const bgTop = dim
    ? mixHex(background, "#0e141b", 0.6)
    : mixHex(background, accent, 0.18);
  const bgBottom = dim ? shade(bgTop, -8) : shade(background, -14);
  const border = dim ? withAlpha(OFF_ACCENT, 0.38) : withAlpha(accent, 0.55);
  const borderWidth = dim ? 1.6 : 2.4;
  const ringFill = dim ? "rgba(100, 116, 139, 0.06)" : withAlpha(accent, 0.12);
  const ringStroke = dim
    ? withAlpha(OFF_ACCENT, 0.2)
    : withAlpha(accent, 0.32);
  const iconStroke = dim ? "#8a9aab" : accent;
  const labelFill = dim ? "#7b8b9a" : "#e6f2fb";
  const label = showLabel
    ? `<text x="72" y="127" text-anchor="middle" ` +
      `font-family="Segoe UI, Arial, sans-serif" font-size="18" ` +
      `font-weight="600" fill="${labelFill}">${escapeXml(text)}</text>`
    : "";
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="144" height="144" ` +
    `viewBox="0 0 144 144">` +
    `<defs><linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">` +
    `<stop offset="0" stop-color="${bgTop}"/>` +
    `<stop offset="1" stop-color="${bgBottom}"/>` +
    `</linearGradient></defs>` +
    `<rect x="3" y="3" width="138" height="138" rx="20" fill="url(#bg)" ` +
    `stroke="${border}" stroke-width="${borderWidth}"/>` +
    `<circle cx="72" cy="62" r="40" fill="${ringFill}" ` +
    `stroke="${ringStroke}" stroke-width="1.5"/>` +
    `<g transform="translate(48,38) scale(2)" fill="none" ` +
    `stroke="${iconStroke}" stroke-width="1.7" stroke-linecap="round" ` +
    `stroke-linejoin="round">${iconMarkup(icon)}</g>` +
    `<circle cx="118" cy="27" r="5" fill="${stateColor}"/>` +
    `${label}</svg>`
  );
}

function arcSvg({ background, text, state, phase, showLabel }) {
  const meta = STATE_META[state] || STATE_META.idle;
  const color = meta.color;
  const center = 72;
  const spin = meta.spin || 10;
  const angle = (phase / 1000) * (360 / spin);
  const angle2 = -angle * 0.45;

  const bars = [];
  for (let index = 0; index < 32; index += 1) {
    const a = (index / 32) * Math.PI * 2 - Math.PI / 2;
    const major = index % 4 === 0;
    const wave = 0.5 + 0.5 * Math.sin(phase / 170 + index * 0.6);
    const boost = state === "idle" ? 4 : 13;
    const length =
      (major ? 5 : 2.5) +
      boost * (major ? 0.35 + 0.65 * wave : 0.15 + 0.35 * wave);
    const inner = 47;
    const outer = inner + length;
    const opacity = (major ? 0.55 : 0.25) + 0.35 * wave;
    bars.push(
      `<line x1="${(center + Math.cos(a) * inner).toFixed(1)}" ` +
        `y1="${(center + Math.sin(a) * inner).toFixed(1)}" ` +
        `x2="${(center + Math.cos(a) * outer).toFixed(1)}" ` +
        `y2="${(center + Math.sin(a) * outer).toFixed(1)}" ` +
        `stroke="${color}" stroke-width="${major ? 3 : 2}" ` +
        `stroke-linecap="round" opacity="${opacity.toFixed(2)}"/>`,
    );
  }

  const label =
    showLabel && text
      ? `<rect x="24" y="116" width="96" height="20" rx="10" ` +
        `fill="${background}" fill-opacity="0.85" ` +
        `stroke="${withAlpha(color, 0.35)}"/>` +
        `<text x="72" y="130" text-anchor="middle" ` +
        `font-family="Segoe UI, Arial, sans-serif" font-size="13" ` +
        `font-weight="600" fill="${color}">${escapeXml(text)}</text>`
      : "";

  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="144" height="144" ` +
    `viewBox="0 0 144 144">` +
    `<defs><radialGradient id="halo" cx="50%" cy="50%" r="60%">` +
    `<stop offset="0%" stop-color="${color}" stop-opacity="0.22"/>` +
    `<stop offset="70%" stop-color="${color}" stop-opacity="0.03"/>` +
    `<stop offset="100%" stop-color="${color}" stop-opacity="0"/>` +
    `</radialGradient>` +
    `<filter id="glow"><feGaussianBlur stdDeviation="4"/></filter></defs>` +
    `<rect x="2" y="2" width="140" height="140" rx="22" fill="${background}"/>` +
    `<circle cx="${center}" cy="${center}" r="68" fill="url(#halo)"/>` +
    `<g opacity="0.9">${bars.join("")}</g>` +
    `<g transform="rotate(${angle.toFixed(1)} ${center} ${center})" ` +
    `fill="none" stroke="${color}">` +
    `<circle cx="${center}" cy="${center}" r="58" stroke-opacity="0.25" ` +
    `stroke-width="1.5" stroke-dasharray="3 9"/>` +
    `<circle cx="${center}" cy="${center}" r="51" stroke-opacity="0.65" ` +
    `stroke-width="3" stroke-dasharray="72 250" stroke-linecap="round"/>` +
    `</g>` +
    `<g transform="rotate(${angle2.toFixed(1)} ${center} ${center})" ` +
    `fill="none" stroke="${color}">` +
    `<circle cx="${center}" cy="${center}" r="43" stroke-opacity="0.35" ` +
    `stroke-width="6" stroke-dasharray="11 27" stroke-linecap="round"/>` +
    `</g>` +
    `<circle cx="${center}" cy="${center}" r="30" fill="${color}" ` +
    `opacity="${state === "idle" ? 0.12 : 0.22}" filter="url(#glow)"/>` +
    `<circle cx="${center}" cy="${center}" r="24" fill="${color}" ` +
    `opacity="0.18"/>` +
    `<circle cx="${center}" cy="${center}" r="16" fill="${color}"/>` +
    `<circle cx="${center}" cy="${center}" r="16" fill="none" ` +
    `stroke="${shade(color, 45)}" stroke-width="2" opacity="0.7"/>` +
    `${label}</svg>`
  );
}

function svgDataUri(svg) {
  return (
    "data:image/svg+xml;base64," + Buffer.from(svg, "utf8").toString("base64")
  );
}

function send(event, context, payload) {
  if (socket) socket.send({ event, context, payload });
}

function renderKey(context, now) {
  const entry = keys.get(context);
  if (!entry) return;
  const settings = settingsFor(entry.uuid, entry.settings);
  const view = deriveView(entry.uuid, latestStatus);
  const text = settings.label || view.text;
  const stateStyle = settings.stateColors ? view.stateStyle : null;
  const icon = stateStyle ? stateStyle.icon : settings.icon;
  const accent = stateStyle ? stateStyle.accent : settings.accent;
  const dim = stateStyle ? Boolean(stateStyle.dim) : false;
  const svg =
    settings.template === "arc"
      ? arcSvg({
          background: settings.background,
          text,
          state: view.state,
          phase: now,
          showLabel: settings.showLabel,
        })
      : iconSvg({
          icon,
          accent,
          background: settings.background,
          text,
          stateColor: view.stateColor,
          showLabel: settings.showLabel,
          dim,
        });
  const image = svgDataUri(svg);
  if (settings.template !== "arc" && entry.lastImage === image) return;
  entry.lastImage = image;
  send("setImage", context, { image });
}

function renderAll() {
  const now = Date.now();
  keys.forEach((_, context) => renderKey(context, now));
}

async function refreshStatus() {
  latestStatus = await request("/status");
  renderAll();
}

/* ------------------------------------------------------------------ */
/* Stream Deck events                                                  */
/* ------------------------------------------------------------------ */

function actionNameFor(uuid, settings) {
  if (uuid === "com.jarvis.control.custom") {
    return (settings && settings.action) || "toggle_mute";
  }
  return ACTIONS[uuid]?.action || null;
}

function handleMessage(message) {
  switch (message.event) {
    case "didReceiveGlobalSettings":
      globalSettings = {
        baseUrl: DEFAULT_BASE,
        token: "",
        ...(message.payload && message.payload.settings),
      };
      void refreshStatus();
      break;
    case "willAppear": {
      const uuid = message.action;
      keys.set(message.context, {
        uuid,
        settings: (message.payload && message.payload.settings) || {},
        lastImage: null,
      });
      renderKey(message.context, Date.now());
      break;
    }
    case "willDisappear":
      keys.delete(message.context);
      break;
    case "didReceiveSettings": {
      const entry = keys.get(message.context);
      if (entry) {
        entry.settings = (message.payload && message.payload.settings) || {};
        entry.lastImage = null;
        renderKey(message.context, Date.now());
      }
      break;
    }
    case "keyDown": {
      const entry = keys.get(message.context);
      const uuid = message.action || (entry && entry.uuid);
      const name = actionNameFor(uuid, entry && entry.settings);
      if (name) {
        void callAction(name).finally(() => {
          setTimeout(() => {
            void refreshStatus();
          }, 150);
        });
      }
      break;
    }
    case "systemDidWakeUp":
      void refreshStatus();
      break;
    default:
      break;
  }
}

function start() {
  const args = {};
  for (let i = 2; i < process.argv.length; i += 2) {
    args[process.argv[i]] = process.argv[i + 1];
  }
  const port = Number(args["-port"]);
  const pluginUUID = args["-pluginUUID"];
  const registerEvent = args["-registerEvent"];
  if (!port || !pluginUUID) return;

  if (!animTimer) {
    animTimer = setInterval(() => {
      const now = Date.now();
      keys.forEach((entry, context) => {
        if (settingsFor(entry.uuid, entry.settings).template === "arc") {
          renderKey(context, now);
        }
      });
    }, ANIM_MS);
  }

  const boot = () => {
    let registered = false;
    socket = connectWebSocket(
      port,
      () => {
        if (registered) return;
        registered = true;
        socket.send({ event: registerEvent, uuid: pluginUUID });
        socket.send({ event: "getGlobalSettings", context: pluginUUID });
        if (!refreshTimer) {
          refreshTimer = setInterval(() => {
            void refreshStatus();
          }, REFRESH_MS);
        }
        void refreshStatus();
      },
      handleMessage,
      () => {
        setTimeout(boot, 1500);
      },
    );
  };

  boot();
}

start();
