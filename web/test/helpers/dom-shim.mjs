// Minimal DOM shim shared by the app smoke test and the bundle test.
// It is intentionally small: enough to boot src/app/main.js and render frames.

class FakeClassList {
  constructor() { this.set = new Set(); }
  add(name) { this.set.add(name); }
  remove(name) { this.set.delete(name); }
  toggle(name, force) {
    const on = force ?? !this.set.has(name);
    if (on) this.set.add(name); else this.set.delete(name);
    return on;
  }
  contains(name) { return this.set.has(name); }
}

function fakeElement(id) {
  const listeners = new Map();
  const node = {
    id,
    tagName: 'div',
    type: '',
    title: '',
    style: {},
    children: [],
    textContent: '',
    classList: new FakeClassList(),
    addEventListener(type, fn) {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
    removeEventListener() {},
    dispatch(type, event) {
      for (const fn of listeners.get(type) ?? []) fn(event ?? { preventDefault() {}, stopPropagation() {} });
    },
    appendChild(child) { node.children.push(child); child.parentNode = node; return child; },
    remove() {},
    setPointerCapture() {},
    releasePointerCapture() {},
    requestPointerLock() { return Promise.resolve(); },
    getBoundingClientRect() { return { width: 124, height: 124, left: 0, top: 0 }; },
  };
  Object.defineProperty(node, 'innerHTML', {
    get() { return ''; },
    set() { node.children.length = 0; },
  });
  return node;
}

function makeContext() {
  return {
    createImageData(width, height) {
      return { width, height, data: new Uint8ClampedArray(width * height * 4) };
    },
    putImageData() {},
    clearRect() {},
    drawImage() {},
    fillRect() {},
    imageSmoothingEnabled: false,
  };
}

const ELEMENT_IDS = [
  'viewport', 'fps', 'frame', 'res', 'scale', 'chunks', 'quads', 'tris', 'pixels',
  'pos', 'biome', 'mode', 'target', 'selftest', 'help', 'hud', 'start', 'overlay',
  'build', 'touch',
];

/** Build a sandbox object plus helpers; `install()` maps it onto globalThis. */
export function createDomSandbox({ width = 800, height = 600 } = {}) {
  const elements = new Map();
  const canvas = fakeElement('viewport');
  canvas.width = 0;
  canvas.height = 0;
  canvas.getContext = () => makeContext();
  elements.set('viewport', canvas);

  for (const id of ELEMENT_IDS) {
    if (!elements.has(id)) elements.set(id, fakeElement(id));
  }

  const document = {
    getElementById: (id) => elements.get(id) ?? null,
    createElement: (tag) => fakeElement(tag),
    createTextNode: (text) => ({ textContent: text }),
    addEventListener() {},
    pointerLockElement: null,
  };

  const frames = [];
  const sandbox = {
    document,
    window: {
      innerWidth: width,
      innerHeight: height,
      devicePixelRatio: 1,
      navigator: { maxTouchPoints: 0 },
      addEventListener() {},
      requestAnimationFrame: (fn) => { frames.push(fn); return frames.length; },
      setTimeout: () => 0,
      matchMedia: () => ({ matches: false, addEventListener() {} }),
    },
    requestAnimationFrame: (fn) => { frames.push(fn); return frames.length; },
    fetch: async () => ({ ok: false, json: async () => ({}) }),
    performance: { now: () => Date.now() },
    console: { log() {}, warn() {}, error() {} },
    setTimeout: () => 0,
    clearTimeout: () => {},
  };

  // Some Node globals (navigator, performance) are getter-only: skip those
  // rather than throwing, and remember exactly what we replaced.
  const installed = [];

  const restore = () => {
    for (const { key, had, previous } of installed.reverse()) {
      if (had) globalThis[key] = previous;
      else delete globalThis[key];
    }
    installed.length = 0;
  };

  const install = () => {
    for (const [key, value] of Object.entries(sandbox)) {
      const had = Object.prototype.hasOwnProperty.call(globalThis, key);
      const previous = had ? globalThis[key] : undefined;
      try {
        globalThis[key] = value;
      } catch {
        continue;
      }
      installed.push({ key, had, previous });
    }
    return restore;
  };

  /** Run `count` animation frames, advancing the clock. */
  const runFrames = (count, { stepMs = 16.7, startTime = 1000 } = {}) => {
    let time = startTime;
    for (let i = 0; i < count; i++) {
      const frame = frames.shift();
      if (!frame) throw new Error(`expected frame ${i} to be queued`);
      time += stepMs;
      frame(time);
    }
    return time;
  };

  return { sandbox, frames, canvas, elements, document, install, restore, runFrames };
}
