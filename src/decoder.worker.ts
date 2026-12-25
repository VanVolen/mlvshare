/// <reference lib="webworker" />
/**
 * Socket, decoder and drawing live here, away from the interface, so nothing
 * the window does can delay a frame. Each frame is acknowledged once drawn;
 * the host uses that to keep the delay low.
 */
let ws: WebSocket;
let ctx: OffscreenCanvasRenderingContext2D;
let canvas: OffscreenCanvas;
let decoder: VideoDecoder | null = null;
let configured = "";
let asked = 0;
const HEADER = 17;
const started = new Map<number, number>();
let decodeMs = 0;

const send = (o: unknown) => ws.readyState === WebSocket.OPEN && ws.send(JSON.stringify(o));

function needKey() {
  const now = performance.now();
  if (now - asked > 300) {
    asked = now;
    send({ t: "needKey" });
  }
}

/** "avc1.PPCCLL" from the stream's own settings. */
function codec(d: Uint8Array): string | null {
  for (let i = 0; i < Math.min(d.length - 7, 512); i++)
    if (d[i] === 0 && d[i + 1] === 0 && d[i + 2] === 1 && (d[i + 3]! & 31) === 7)
      return "avc1." + [d[i + 4]!, d[i + 5]!, d[i + 6]!].map((b) => b.toString(16).padStart(2, "0")).join("");
  return null;
}

function open(config: VideoDecoderConfig) {
  if (decoder && decoder.state !== "closed") decoder.close();
  started.clear();
  decoder = new VideoDecoder({
    output(frame) {
      const seq = frame.timestamp;
      if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
        canvas.width = frame.displayWidth;
        canvas.height = frame.displayHeight;
      }
      ctx.drawImage(frame, 0, 0);
      frame.close();
      send({ t: "ack", s: seq });
      const at = started.get(seq);
      started.delete(seq);
      if (at !== undefined) decodeMs = decodeMs * 0.9 + (performance.now() - at) * 0.1;
    },
    error(e) {
      console.warn("decoder", e);
      configured = "";
      needKey();
    },
  });
  decoder.configure(config);
}

function frame(buf: ArrayBuffer) {
  const v = new DataView(buf);
  const key = v.getUint8(0) === 1;
  const seq = v.getUint32(1, true);
  const [w, h] = [v.getUint16(13, true), v.getUint16(15, true)];
  const data = new Uint8Array(buf, HEADER);
  if (key) {
    const c = codec(data);
    const id = `${c} ${w}x${h}`;
    if (c && id !== configured) {
      const base = { codec: c, codedWidth: w, codedHeight: h, optimizeForLatency: true, colorSpace: { primaries: "bt709", transfer: "bt709", matrix: "bt709", fullRange: false } } as VideoDecoderConfig;
      open({ ...base, hardwareAcceleration: "prefer-hardware" });
      configured = id;
      postMessage({ type: "size", w, h });
    }
  }
  if (!configured || !decoder || decoder.state !== "configured") {
    send({ t: "ack", s: seq });
    return needKey();
  }
  started.set(seq, performance.now());
  try {
    decoder.decode(new EncodedVideoChunk({ type: key ? "key" : "delta", timestamp: seq, data }));
  } catch {
    // A delta frame right after a restart; a key frame is on its way.
    send({ t: "ack", s: seq });
    needKey();
  }
}

onmessage = (e: MessageEvent) => {
  const m = e.data;
  if (m.type === "start") {
    canvas = m.canvas;
    ctx = canvas.getContext("2d", { alpha: false, desynchronized: true }) as OffscreenCanvasRenderingContext2D;
    ws = new WebSocket(m.url);
    ws.binaryType = "arraybuffer";
    ws.onmessage = (ev) => {
      if (typeof ev.data !== "string") return frame(ev.data);
      const msg = JSON.parse(ev.data);
      if (msg.t === "stat") msg.decodeMs = decodeMs;
      postMessage({ type: "msg", msg });
    };
    ws.onclose = () => postMessage({ type: "closed" });
  } else if (m.type === "send" && ws) send(m.msg);
};
