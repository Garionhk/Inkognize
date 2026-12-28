// A picture that can be made larger: wheel, pinch or double tap to zoom, drag to move.

const MOST = 8;

/**
 * Make `picture` inside `stage` zoomable. `turned` is told when someone swipes over a picture that isn't
 * enlarged (1 is forward), and `changed` gets the new scale.
 */
export function zoomable(stage, picture, { turned, changed }) {
  let scale = 1, x = 0, y = 0; // The shift from the middle of the stage, in pixels.
  const touches = new Map();
  let start = null, lastTap = null, two = false;

  const draw = () => {
    const room = (size, space) => Math.max(0, (size * scale - space) / 2);
    const across = room(picture.offsetWidth, stage.clientWidth), down = room(picture.offsetHeight, stage.clientHeight);
    x = Math.min(across, Math.max(-across, x));
    y = Math.min(down, Math.max(-down, y));
    picture.style.transform = `translate(${x}px, ${y}px) scale(${scale})`;
    stage.classList.toggle("large", scale > 1);
    changed?.(scale);
  };
  /** Zoom, and keep what is at this place of the stage where it is. */
  const zoom = (next, [px, py] = [0, 0]) => {
    next = Math.min(MOST, Math.max(1, next));
    x = px - ((px - x) / scale) * next;
    y = py - ((py - y) / scale) * next;
    scale = next;
    draw();
  };
  const place = (e) => {
    const r = stage.getBoundingClientRect();
    return [e.clientX - r.left - r.width / 2, e.clientY - r.top - r.height / 2];
  };
  const spread = () => {
    const [a, b] = [...touches.values()];
    return { apart: Math.hypot(a[0] - b[0], a[1] - b[1]), middle: [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2] };
  };

  stage.addEventListener("wheel", (e) => {
    e.preventDefault();
    zoom(scale * Math.exp(-e.deltaY * (e.ctrlKey ? 0.01 : 0.0015)), place(e));
  }, { passive: false });
  stage.addEventListener("pointerdown", (e) => {
    if (e.button || e.target.closest("button")) return;
    stage.setPointerCapture(e.pointerId);
    touches.set(e.pointerId, place(e));
    if (touches.size === 1) {
      start = place(e);
      two = false;
    } else two = true;
  });
  stage.addEventListener("pointermove", (e) => {
    if (!touches.has(e.pointerId)) return;
    if (touches.size === 2) {
      const before = spread();
      touches.set(e.pointerId, place(e));
      const now = spread();
      x += now.middle[0] - before.middle[0];
      y += now.middle[1] - before.middle[1];
      zoom(scale * (now.apart / Math.max(1, before.apart)), now.middle);
      return;
    }
    const [ax, ay] = touches.get(e.pointerId), [bx, by] = place(e);
    touches.set(e.pointerId, [bx, by]);
    if (scale > 1) {
      x += bx - ax;
      y += by - ay;
      draw();
    }
  });
  const end = (e) => {
    if (!touches.delete(e.pointerId) || touches.size || two || e.type === "pointercancel") return;
    const at = place(e), dx = at[0] - start[0], dy = at[1] - start[1];
    if (Math.hypot(dx, dy) < 8) {
      const twice = lastTap && e.timeStamp - lastTap.time < 320 && Math.hypot(at[0] - lastTap.at[0], at[1] - lastTap.at[1]) < 30;
      lastTap = twice ? null : { time: e.timeStamp, at };
      if (twice) zoom(scale > 1 ? 1 : 2.5, at);
    } else if (scale === 1 && Math.abs(dx) > 50 && Math.abs(dx) > 1.5 * Math.abs(dy)) turned?.(dx < 0 ? 1 : -1);
  };
  stage.addEventListener("pointerup", end);
  stage.addEventListener("pointercancel", end);
  return { by: (factor) => zoom(scale * factor), reset: () => zoom(1), move: (dx, dy) => { x += dx; y += dy; draw(); }, get scale() { return scale; } };
}

/** Swipe left for the next page (1), right for the one before (-1). */
export function swipes(el, turned) {
  let from = null;
  el.addEventListener("touchstart", (e) => {
    const { clientX: x, clientY: y } = e.touches[0];
    // The edges belong to the browser, and an enlarged screen is moved with the finger.
    const free = e.touches.length === 1 && x > 24 && x < innerWidth - 24 && (visualViewport?.scale ?? 1) < 1.05 && !e.target.closest("input, textarea, select, dialog");
    from = free ? { x, y, time: e.timeStamp } : null;
  }, { passive: true });
  el.addEventListener("touchend", (e) => {
    if (!from) return;
    const dx = e.changedTouches[0].clientX - from.x, dy = e.changedTouches[0].clientY - from.y;
    if (e.timeStamp - from.time < 800 && Math.abs(dx) > 60 && Math.abs(dx) > 2 * Math.abs(dy)) turned(dx < 0 ? 1 : -1);
    from = null;
  }, { passive: true });
}
