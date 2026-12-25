import * as THREE from "three";
import { EffectComposer } from "three/addons/postprocessing/EffectComposer.js";
import { RenderPass } from "three/addons/postprocessing/RenderPass.js";
import { UnrealBloomPass } from "three/addons/postprocessing/UnrealBloomPass.js";
import { OutputPass } from "three/addons/postprocessing/OutputPass.js";
import { RoomEnvironment } from "three/addons/environments/RoomEnvironment.js";
import { STATIONS, buildSwitchboard } from "./switchboard.js";

const base = new URL(".", document.currentScript.src).pathname.replace(/\/$/, "");
const root = document.documentElement;
const canvas = document.querySelector("#scene");
const small = matchMedia("(max-width: 820px)").matches;
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;

// `?still=board` draws one photograph for the page, `?live` skips the check of the graphics card.
const asked = new URLSearchParams(location.search);
const photo = asked.get("still");

/** Without a graphics card the processor draws, and the whole page would wait for it: the photograph is better. */
function slowCard() {
  const gl = document.createElement("canvas").getContext("webgl2");
  if (!gl) return true;
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  const card = String(info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER));
  gl.getExtension("WEBGL_lose_context")?.loseContext();
  return /swiftshader|llvmpipe|software|basic render/i.test(card);
}

async function start() {
  if (!photo && !asked.has("live") && slowCard()) return;
  const face = new FontFace("Space Grotesk", `url(${base}/space-grotesk-latin-wght-normal.woff2)`, { weight: "300 700" });
  await face.load().then((loaded) => document.fonts.add(loaded), () => {});
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: false, powerPreference: "high-performance" });
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.2;
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = THREE.PCFShadowMap;
  renderer.shadowMap.autoUpdate = false;
  renderer.shadowMap.needsUpdate = true;
  // The drawing was taken back: the photograph under the canvas stays.
  canvas.addEventListener("webglcontextlost", () => {
    renderer.setAnimationLoop(null);
    root.classList.remove("live");
  });

  const scene = new THREE.Scene();
  scene.background = new THREE.Color("#0b0a09");
  scene.fog = new THREE.Fog("#0b0a09", 3, 7);
  scene.environment = new THREE.PMREMGenerator(renderer).fromScene(new RoomEnvironment(), 0.04).texture;
  scene.environmentIntensity = 0.22;
  const camera = new THREE.PerspectiveCamera(40, 1, 0.05, 20);
  const board = await buildSwitchboard(scene, base, small, JSON.parse(canvas.dataset.board));
  board.set(JSON.parse(canvas.dataset.state));
  addEventListener("switchboard:state", (event) => board.set(event.detail));

  const composer = new EffectComposer(renderer, new THREE.WebGLRenderTarget(1, 1, { type: THREE.HalfFloatType, samples: 4 }));
  composer.addPass(new RenderPass(scene, camera));
  const bloom = new UnrealBloomPass(new THREE.Vector2(1, 1), 0.24, 0.45, 0.94);
  composer.addPass(bloom);
  composer.addPass(new OutputPass());
  let ratio = Math.min(devicePixelRatio, small ? 1.5 : 1.75);
  const view = { width: 1, height: 1 };
  const resize = () => {
    view.width = canvas.clientWidth;
    view.height = canvas.clientHeight;
    renderer.setPixelRatio(ratio);
    renderer.setSize(view.width, view.height, false);
    composer.setPixelRatio(ratio);
    composer.setSize(view.width, view.height);
    camera.aspect = view.width / view.height;
  };
  const stops = [...document.querySelectorAll("[data-station]")];
  let rests = [];
  const measure = () => { rests = stops.map((s) => s.offsetTop + s.offsetHeight / 2 - innerHeight / 2); };
  const settle = () => { resize(); measure(); };
  addEventListener("resize", settle);
  new ResizeObserver(measure).observe(document.body);
  settle();

  // Wide windows keep the board beside the words; narrow ones above them.
  const framed = ({ fov, side }) => {
    const shape = view.width / view.height;
    if (shape > 1.2) return { fov, side, up: 0 };
    const wider = Math.max(1, 1.12 / shape);
    return { fov: THREE.MathUtils.radToDeg(2 * Math.atan(Math.tan(THREE.MathUtils.degToRad(fov / 2)) * wider)), side: 0, up: shape < 0.75 ? 0.23 : 0.2 };
  };
  let place = () => {
    let i = 0;
    while (i < rests.length - 2 && rests[i + 1] <= scrollY) i++;
    const k = THREE.MathUtils.smoothstep((scrollY - rests[i]) / Math.max(1, rests[i + 1] - rests[i]), 0.08, 0.92);
    const [a, b] = [STATIONS[stops[i].dataset.station], STATIONS[stops[i + 1].dataset.station]];
    const [fa, fb] = [framed(a), framed(b)];
    const mix = (x, y) => x + (y - x) * k;
    return { from: a.from.map((v, n) => mix(v, b.from[n])), at: a.at.map((v, n) => mix(v, b.at[n])), fov: mix(fa.fov, fb.fov), side: mix(fa.side, fb.side), up: mix(fa.up, fb.up) };
  };
  const now = place();
  const pointer = new THREE.Vector2();
  const drift = new THREE.Vector2();
  const look = new THREE.Vector3();
  const aim = (ease) => {
    const goal = place();
    for (const part of ["fov", "side", "up"]) now[part] += (goal[part] - now[part]) * ease;
    for (const part of ["from", "at"]) now[part] = now[part].map((v, n) => v + (goal[part][n] - v) * ease);
    camera.position.set(now.from[0] + drift.x * 0.07, now.from[1] - drift.y * 0.04, now.from[2]);
    camera.fov = now.fov;
    camera.setViewOffset(view.width, view.height, -now.side * view.width, now.up * view.height, view.width, view.height);
    camera.lookAt(look.fromArray(now.at));
    camera.updateProjectionMatrix();
  };

  // A socket or a key answers a click: the page decides what it does.
  const ray = new THREE.Raycaster();
  const spot = new THREE.Vector2();
  const under = (event) => {
    if (event.target !== canvas && !event.target.closest?.("[data-pass]")) return null;
    ray.setFromCamera(spot.set((event.clientX / view.width) * 2 - 1, 1 - (event.clientY / view.height) * 2), camera);
    return ray.intersectObjects(board.pick)[0]?.object.userData.pick ?? null;
  };
  addEventListener("pointermove", (event) => {
    if (event.pointerType === "touch") return;
    pointer.set((event.clientX / view.width) * 2 - 1, (event.clientY / view.height) * 2 - 1);
    root.classList.toggle("pointing", Boolean(under(event)));
  });
  addEventListener("click", (event) => {
    const hit = under(event);
    if (hit) dispatchEvent(new CustomEvent("switchboard:pick", { detail: hit }));
  });

  if (photo) {
    ratio = 1;
    resize();
    const s = framed(STATIONS[photo]);
    Object.assign(now, { from: [...STATIONS[photo].from], at: [...STATIONS[photo].at], ...s });
    place = () => ({ ...now });
    board.tick(0, 1, true);
    aim(1);
    composer.render();
    root.classList.add("live");
    root.dataset.ready = "yes";
    return;
  }

  const clock = new THREE.Timer();
  let slow = 0;
  let frame = 0;
  let stuck = 0;
  let stopped = false;
  let last = scrollY;
  const draw = () => {
    clock.update();
    const passed = clock.getDelta();
    // A card this slow holds the page still: back to the photograph.
    if (++frame > 3 && passed > 0.25 && ++stuck > 4 && !asked.has("live")) {
      renderer.setAnimationLoop(null);
      root.classList.remove("live");
      stopped = true;
      return;
    }
    const dt = Math.min(passed, 0.05);
    if (!still) drift.lerp(pointer, 1 - Math.exp(-dt * 2.5));
    aim(still ? 1 : 1 - Math.exp(-dt * 7));
    if (board.tick(clock.getElapsed(), dt, still)) renderer.shadowMap.needsUpdate = true;
    // Nobody sees the board under the pages that follow it.
    if (scrollY > rests.at(-1) + innerHeight * 1.5 && last > rests.at(-1) + innerHeight * 1.5) return;
    last = scrollY;
    composer.render();
    if (frame > 40) slow = dt > 0.03 ? slow + 1 : Math.max(0, slow - 1);
    if (slow > 45) {
      slow = 0;
      if (ratio > 1) { ratio = 1; resize(); } else bloom.enabled = false;
    }
  };
  await renderer.compileAsync(scene, camera);
  draw();
  root.classList.add("live");
  renderer.setAnimationLoop(draw);
  document.addEventListener("visibilitychange", () => renderer.setAnimationLoop(document.hidden || stopped ? null : draw));
}

start().catch((error) => console.error(error));
