/*
 * Stream Deck plugin for J.A.R.V.I.S.
 *
 * The Stream Deck app launches this file with Node and expects a WebSocket
 * back to the app. No external dependencies are used, so the plugin can be
 * dropped into the Stream Deck plugins folder as-is.
 */
"use strict";

const net = require("net");
const http = require("http");
const https = require("https");
const crypto = require("crypto");

const DEFAULT_BASE = "http://127.0.0.1:47822";
const REFRESH_MS = 3000;

const ACTIONS = {
  "com.jarvis.control.mute": { action: "toggle_mute", label: "MUTE" },
  "com.jarvis.control.handsfree": {
    action: "toggle_hands_free",
    label: "HANDS",
  },
  "com.jarvis.control.voice": { action: "voice_toggle", label: "VOICE" },
  "com.jarvis.control.hud": { action: "toggle_hud", label: "HUD" },
  "com.jarvis.control.main": { action: "toggle_main", label: "MAIN" },
  "com.jarvis.control.custom": { action: null, label: "JARVIS" },
};

let globalSettings = { baseUrl: DEFAULT_BASE, token: "" };
const keys = new Map();
let socket = null;
let refreshTimer = null;

/* ------------------------------------------------------------------ */
/* Minimal WebSocket client (RFC 6455, client -> server frames masked) */
/* ------------------------------------------------------------------ */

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
    close() {
      client.end();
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
    const req = lib.request(url, { method: "GET", headers, timeout: 2000 }, (res) => {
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
    });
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
/* Stream Deck glue                                                    */
/* ------------------------------------------------------------------ */

function send(event, context, payload) {
  if (socket) socket.send({ event, context, payload });
}

function setTitle(context, title) {
  send("setTitle", context, { title, target: 0 });
}

function placeholder(uuid) {
  const def = ACTIONS[uuid];
  return `${def ? def.label : "JARVIS"}\n…`;
}

function titleFor(uuid, settings, status) {
  if (!status || status.ok === false) {
    return `${ACTIONS[uuid]?.label || "JARVIS"}\nOFFLINE`;
  }
  switch (uuid) {
    case "com.jarvis.control.mute":
      return `MUTE\n${status.muted ? "ON" : "OFF"}`;
    case "com.jarvis.control.handsfree":
      return `HANDS\n${status.handsFree ? "ON" : "OFF"}`;
    case "com.jarvis.control.voice":
      return `VOICE\n${status.listening ? "LISTEN" : "READY"}`;
    case "com.jarvis.control.hud":
      return `HUD\n${status.hudVisible ? "ON" : "OFF"}`;
    case "com.jarvis.control.main":
      return "MAIN";
    default: {
      const name = (settings && settings.label) || "JARVIS";
      return name;
    }
  }
}

async function refreshKey(context) {
  const entry = keys.get(context);
  if (!entry) return;
  const status = await request("/status");
  const current = keys.get(context);
  if (!current) return;
  setTitle(context, titleFor(entry.uuid, entry.settings, status));
}

function refreshAll() {
  keys.forEach((_, context) => {
    void refreshKey(context);
  });
}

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
      refreshAll();
      break;
    case "willAppear": {
      const uuid = message.action;
      keys.set(message.context, {
        uuid,
        settings: (message.payload && message.payload.settings) || {},
      });
      setTitle(message.context, placeholder(uuid));
      void refreshKey(message.context);
      break;
    }
    case "willDisappear":
      keys.delete(message.context);
      break;
    case "didReceiveSettings": {
      const entry = keys.get(message.context);
      if (entry) {
        entry.settings = (message.payload && message.payload.settings) || {};
        void refreshKey(message.context);
      }
      break;
    }
    case "keyDown": {
      const entry = keys.get(message.context);
      const uuid = message.action || (entry && entry.uuid);
      const name = actionNameFor(uuid, entry && entry.settings);
      if (name) {
        void callAction(name).finally(() => {
          setTimeout(() => void refreshKey(message.context), 150);
        });
      }
      break;
    }
    case "systemDidWakeUp":
      refreshAll();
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
          refreshTimer = setInterval(refreshAll, REFRESH_MS);
        }
      },
      handleMessage,
      () => {
        // Stream Deck restarted or dropped the socket: reconnect shortly.
        setTimeout(boot, 1500);
      },
    );
  };

  boot();
}

start();
