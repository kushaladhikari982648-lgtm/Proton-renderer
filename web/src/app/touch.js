// On-screen controls for touch devices (phones, tablets, the Android APK).
//
// The geometry maths is pure so it can be unit tested without a DOM; the DOM
// layer only translates pointer events into input flags and camera deltas.

/** Convert a joystick offset into a normalised movement vector. */
export function stickVector(dx, dy, radius, deadzone = 0.18) {
  const magnitude = Math.hypot(dx, dy);
  if (radius <= 0 || magnitude < radius * deadzone) {
    return { forward: 0, right: 0, magnitude: 0, clamped: false };
  }
  const scale = Math.min(1, magnitude / radius);
  return {
    // `+ 0` normalises -0 so callers and tests see a plain zero.
    forward: clamp(-dy / radius) + 0,
    right: clamp(dx / radius) + 0,
    magnitude: scale,
    clamped: magnitude > radius,
  };
}

function clamp(value) {
  return Math.max(-1, Math.min(1, value));
}

/** Movement thresholds: a small push should not trigger walking. */
export function applyStick(stick, input, { walk = 0.28, sprint = 0.92 } = {}) {
  input.forward = stick.forward > walk;
  input.back = stick.forward < -walk;
  input.right = stick.right > walk;
  input.left = stick.right < -walk;
  input.sprint = stick.magnitude > sprint;
  return input;
}

/** True when the current device expects touch input rather than a keyboard. */
export function isTouchDevice(win = typeof window !== 'undefined' ? window : undefined) {
  if (!win) return false;
  if (win.PROTON_FORCE_TOUCH) return true;
  if (typeof win.matchMedia === 'function' && win.matchMedia('(pointer: coarse)').matches) return true;
  return 'ontouchstart' in win && (win.navigator?.maxTouchPoints ?? 0) > 0;
}

/**
 * Build the on-screen controls.
 *
 * `handlers.breakBlock`/`placeBlock` run the same code as the mouse buttons, and
 * the stick writes straight into the shared `input` object, so the physics code
 * does not care which device drove it.
 */
export function createTouchControls({
  root,
  canvas,
  player,
  input,
  handlers = {},
  doc = document,
  lookSensitivity = 0.0042,
}) {
  if (!root || !canvas) throw new Error('touch controls need a root element and canvas');
  root.classList.remove('hidden');
  root.innerHTML = '';
  const add = (tag, className, text) => {
    const node = doc.createElement(tag);
    node.className = className;
    if (text != null) node.textContent = text;
    root.appendChild(node);
    return node;
  };

  // ---- movement stick -----------------------------------------------------
  const pad = add('div', 'touch-stick');
  const knob = doc.createElement('div');
  knob.className = 'touch-knob';
  pad.appendChild(knob);
  const radius = 56;
  let stickPointer = null;

  const setKnob = (dx, dy) => {
    knob.style.transform = `translate(${dx}px, ${dy}px)`;
  };

  const onStickDown = (event) => {
    if (stickPointer !== null) return;
    stickPointer = event.pointerId;
    pad.setPointerCapture?.(event.pointerId);
    onStickMove(event);
    event.preventDefault();
  };

  const onStickMove = (event) => {
    if (event.pointerId !== stickPointer) return;
    const rect = pad.getBoundingClientRect();
    const dx = event.clientX - (rect.left + rect.width / 2);
    const dy = event.clientY - (rect.top + rect.height / 2);
    const stick = stickVector(dx, dy, radius);
    // Visual knob follows the finger but stays inside the pad.
    const length = Math.hypot(dx, dy) || 1;
    const limited = Math.min(length, radius);
    knob.style.transform = `translate(${(dx / length) * limited}px, ${(dy / length) * limited}px)`;
    applyStick(stick, input);
    event.preventDefault();
  };

  const onStickUp = (event) => {
    if (event.pointerId !== stickPointer) return;
    stickPointer = null;
    setKnob(0, 0);
    input.forward = input.back = input.left = input.right = input.sprint = false;
  };

  pad.addEventListener('pointerdown', onStickDown);
  pad.addEventListener('pointermove', onStickMove);
  pad.addEventListener('pointerup', onStickUp);
  pad.addEventListener('pointercancel', onStickUp);

  // ---- action buttons -----------------------------------------------------
  const cluster = add('div', 'touch-actions');
  const button = (label, className, onPress, { repeat = false } = {}) => {
    const node = doc.createElement('button');
    node.className = `touch-button ${className}`;
    node.textContent = label;
    node.type = 'button';
    let pressed = false;
    const press = (event) => {
      pressed = true;
      node.classList.add('active');
      onPress(true);
      event.preventDefault();
      event.stopPropagation();
    };
    const release = (event) => {
      if (!pressed) return;
      pressed = false;
      node.classList.remove('active');
      if (!repeat) onPress(false);
      event?.preventDefault?.();
    };
    node.addEventListener('pointerdown', press);
    node.addEventListener('pointerup', release);
    node.addEventListener('pointercancel', release);
    node.addEventListener('pointerleave', release);
    cluster.appendChild(node);
    return node;
  };

  button('⛏', 'break', () => handlers.breakBlock?.());
  button('▣', 'place', () => handlers.placeBlock?.());
  button('✈', 'fly', () => handlers.toggleFly?.());
  button('▲', 'up', (down) => { input.jump = down; if (down && !player.flying) input.jump = true; }, { repeat: true });
  button('▼', 'down', (down) => { input.down = down; }, { repeat: true });

  // ---- look drag ----------------------------------------------------------
  let lookPointer = null;
  let lastX = 0;
  let lastY = 0;
  const onLookDown = (event) => {
    if (lookPointer !== null || event.pointerType === 'mouse') return;
    lookPointer = event.pointerId;
    lastX = event.clientX;
    lastY = event.clientY;
    canvas.setPointerCapture?.(event.pointerId);
    event.preventDefault();
  };
  const onLookMove = (event) => {
    if (event.pointerId !== lookPointer) return;
    const dx = event.clientX - lastX;
    const dy = event.clientY - lastY;
    lastX = event.clientX;
    lastY = event.clientY;
    player.look(-dx * lookSensitivity, -dy * lookSensitivity);
    event.preventDefault();
  };
  const onLookUp = (event) => {
    if (event.pointerId !== lookPointer) return;
    lookPointer = null;
  };
  canvas.addEventListener('pointerdown', onLookDown);
  canvas.addEventListener('pointermove', onLookMove);
  canvas.addEventListener('pointerup', onLookUp);
  canvas.addEventListener('pointercancel', onLookUp);

  return {
    dispose() {
      pad.removeEventListener('pointerdown', onStickDown);
      pad.removeEventListener('pointermove', onStickMove);
      pad.removeEventListener('pointerup', onStickUp);
      pad.removeEventListener('pointercancel', onStickUp);
      canvas.removeEventListener('pointerdown', onLookDown);
      canvas.removeEventListener('pointermove', onLookMove);
      canvas.removeEventListener('pointerup', onLookUp);
      canvas.removeEventListener('pointercancel', onLookUp);
      root.classList.add('hidden');
      root.innerHTML = '';
    },
  };
}
