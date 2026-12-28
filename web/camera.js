// The live camera: finds the page outline and warns about bad photos.
let stream = null;

export function stop() {
  stream?.getTracks().forEach((track) => track.stop());
  stream = null;
}

export async function start(video) {
  stop();
  const mine = await navigator.mediaDevices.getUserMedia({
    audio: false,
    video: { facingMode: { ideal: "environment" }, width: { ideal: 4096 }, height: { ideal: 3072 } },
  });
  // The screen may have been left while the user was asked.
  if (!video.isConnected) {
    mine.getTracks().forEach((track) => track.stop());
    return false;
  }
  stream = mine;
  video.srcObject = mine;
  await video.play();
  return true;
}

/** The sharpest photo the device offers, as a JPEG blob. */
export async function take(video) {
  if ("ImageCapture" in window) {
    try {
      const blob = await new ImageCapture(stream.getVideoTracks()[0]).takePhoto();
      if (blob.type === "image/jpeg" || blob.type === "image/png") return blob;
    } catch { /* Not supported by this camera: use the video frame. */ }
  }
  const canvas = document.createElement("canvas");
  canvas.width = video.videoWidth;
  canvas.height = video.videoHeight;
  canvas.getContext("2d").drawImage(video, 0, 0);
  return new Promise((done) => canvas.toBlob(done, "image/jpeg", 0.93));
}

/**
 * What is written on the page in view, as a picture with ink and no paper: the
 * page is pulled straight, and only what is darker than the paper around it stays.
 */
export function ink(video, outline) {
  const [vw, vh] = [video.videoWidth, video.videoHeight];
  const [a, b, c, d] = outline.map(([x, y]) => [x * vw, y * vh]);
  const far = (p, q) => Math.hypot(p[0] - q[0], p[1] - q[1]);
  const shape = (far(a, b) + far(d, c)) / (far(a, d) + far(b, c));
  const h = Math.round(Math.min(640, 640 / shape)), w = Math.round(h * shape);
  const frame = document.createElement("canvas");
  const scale = Math.min(1, 1400 / Math.max(vw, vh));
  frame.width = Math.round(vw * scale);
  frame.height = Math.round(vh * scale);
  const from = frame.getContext("2d", { willReadFrequently: true });
  from.drawImage(video, 0, 0, frame.width, frame.height);
  const source = from.getImageData(0, 0, frame.width, frame.height).data;

  const sheet = document.createElement("canvas");
  sheet.width = w;
  sheet.height = h;
  const to = sheet.getContext("2d");
  const image = to.createImageData(w, h);
  const out = image.data;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const u = (x + 0.5) / w, v = (y + 0.5) / h;
      const at = [0, 1].map((i) => ((a[i] * (1 - u) + b[i] * u) * (1 - v) + (d[i] * (1 - u) + c[i] * u) * v) * scale);
      const i = (Math.min(frame.height - 1, at[1] | 0) * frame.width + Math.min(frame.width - 1, at[0] | 0)) * 4, o = (y * w + x) * 4;
      out[o] = source[i];
      out[o + 1] = source[i + 1];
      out[o + 2] = source[i + 2];
    }
  }
  // The paper: the brightness that most of each small field reaches.
  const FIELD = 20, across = Math.ceil(w / FIELD) + 1, down = Math.ceil(h / FIELD) + 1;
  const paper = new Float32Array(across * down);
  for (let j = 0; j < down; j++) {
    for (let i = 0; i < across; i++) {
      const values = [];
      for (let y = Math.max(0, (j - 1) * FIELD); y < Math.min(h, (j + 1) * FIELD); y += 2) {
        for (let x = Math.max(0, (i - 1) * FIELD); x < Math.min(w, (i + 1) * FIELD); x += 2) values.push(out[(y * w + x) * 4 + 1]);
      }
      values.sort((p, q) => p - q);
      paper[j * across + i] = Math.max(30, values[Math.floor(values.length * 0.8)] ?? 255);
    }
  }
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const i = (x / FIELD) | 0, j = (y / FIELD) | 0, p = x / FIELD - i, q = y / FIELD - j, k = j * across + i;
      const light = (paper[k] * (1 - p) + paper[k + 1] * p) * (1 - q) + (paper[k + across] * (1 - p) + paper[k + across + 1] * p) * q;
      const o = (y * w + x) * 4;
      const dark = Math.min(out[o], out[o + 1], out[o + 2]) / light;
      // The edge of the page may show the table.
      const rim = Math.min(x, y, w - 1 - x, h - 1 - y) < 6;
      out[o + 3] = rim ? 0 : Math.max(0, Math.min(1, (0.8 - dark) * 3)) * 255;
      for (let c = 0; c < 3; c++) out[o + c] *= 0.7;
    }
  }
  to.putImageData(image, 0, 0);
  return sheet;
}

const small = document.createElement("canvas");
const pen = small.getContext("2d", { willReadFrequently: true });

/** Look at the current frame: { warning, outline }. Outline points go from 0 to 1. */
export function inspect(video) {
  const w = 240, h = Math.round((240 * video.videoHeight) / video.videoWidth);
  small.width = w;
  small.height = h;
  pen.drawImage(video, 0, 0, w, h);
  const rgba = pen.getImageData(0, 0, w, h).data;
  const gray = new Uint8Array(w * h);
  const histogram = new Uint32Array(256);
  let sum = 0;
  for (let i = 0; i < gray.length; i++) {
    gray[i] = Math.min(rgba[i * 4], rgba[i * 4 + 1], rgba[i * 4 + 2]);
    histogram[gray[i]]++;
    sum += gray[i];
  }
  const mean = sum / gray.length;

  // Blur: how much neighbouring pixels differ at the sharpest places.
  const edges = [];
  for (let y = 1; y < h - 1; y += 2) {
    for (let x = 1; x < w - 1; x += 2) {
      const i = y * w + x;
      edges.push(Math.abs(4 * gray[i] - gray[i - 1] - gray[i + 1] - gray[i - w] - gray[i + w]));
    }
  }
  edges.sort((a, b) => a - b);
  const sharpness = edges[Math.floor(edges.length * 0.98)] / Math.max(mean, 20);

  // Glare: burnt-out spots, while the rest of the picture is not that bright.
  let burnt = 0;
  for (let v = 253; v < 256; v++) burnt += histogram[v];
  burnt /= gray.length;

  let warning = null;
  if (mean < 38) warning = "dark";
  else if (burnt > 0.01 && burnt < 0.2 && mean < 215) warning = "glare";
  else if (sharpness < 0.12) warning = "blurry";
  return { warning, outline: findOutline(gray, histogram, sum, w, h) };
}

function findOutline(gray, histogram, sum, w, h) {
  let below = 0, belowSum = 0, best = 0, limit = 0;
  for (let v = 0; v < 256; v++) {
    below += histogram[v];
    belowSum += v * histogram[v];
    const above = gray.length - below;
    if (!below || !above) continue;
    const gap = belowSum / below - (sum - belowSum) / above;
    if (below * above * gap * gap > best) {
      best = below * above * gap * gap;
      limit = v;
    }
  }
  if (Math.sqrt(best) / gray.length < 18) return null;
  // Corners are the bright points furthest along each diagonal.
  const score = [Infinity, -Infinity, -Infinity, Infinity];
  const corner = [null, null, null, null];
  let count = 0;
  for (let y = 1; y < h - 1; y++) {
    for (let x = 1; x < w - 1; x++) {
      const i = y * w + x;
      // Ignore single bright pixels.
      if (gray[i] <= limit || gray[i - 1] <= limit || gray[i + 1] <= limit || gray[i - w] <= limit || gray[i + w] <= limit) continue;
      count++;
      const at = [x / w, y / h], plus = x + y, minus = x - y;
      if (plus < score[0]) { score[0] = plus; corner[0] = at; }
      if (minus > score[1]) { score[1] = minus; corner[1] = at; }
      if (plus > score[2]) { score[2] = plus; corner[2] = at; }
      if (minus < score[3]) { score[3] = minus; corner[3] = at; }
    }
  }
  if (corner.some((c) => !c)) return null;
  let area = 0;
  corner.forEach(([x, y], i) => {
    const [nx, ny] = corner[(i + 1) % 4];
    area += (x * ny - nx * y) / 2;
  });
  // The bright area must fill the shape, or it isn't a page.
  return area > 0.12 && count / (w * h) > area * 0.8 ? corner : null;
}
