import * as THREE from "three";
import { GLTFLoader } from "three/addons/loaders/GLTFLoader.js";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";

export const FONT = "'Space Grotesk', system-ui, sans-serif";
export const metal = new THREE.MeshStandardMaterial({ color: "#1c1b1a", roughness: 0.42, metalness: 0.8 });
export const brass = new THREE.MeshStandardMaterial({ color: "#b98a45", roughness: 0.3, metalness: 0.95 });

/** A file lost on a bad connection is asked again: one missing model must not close the room. */
export async function patiently(load, tries = 4) {
  for (let i = 1; ; i++) {
    try {
      return await load();
    } catch (error) {
      if (i === tries) throw error;
      await new Promise((done) => setTimeout(done, 500 * i));
    }
  }
}

export function canvasTexture(width, height, draw) {
  const canvas = Object.assign(document.createElement("canvas"), { width, height });
  draw(canvas.getContext("2d"), width, height);
  const texture = new THREE.CanvasTexture(canvas);
  texture.colorSpace = THREE.SRGBColorSpace;
  texture.anisotropy = 8;
  return texture;
}

export function createKit(scene, base, small) {
  const gltf = new GLTFLoader();
  const images = new THREE.ImageLoader();
  const jobs = [];

  const surface = (name, x, y, low = small) => {
    const map = (kind, srgb) => {
      const t = new THREE.Texture();
      jobs.push(patiently(() => images.loadAsync(`${base}/surfaces/${name}_${kind}${low ? "-m" : ""}.webp`)).then((file) => {
        t.image = file;
        t.needsUpdate = true;
      }));
      t.wrapS = t.wrapT = THREE.RepeatWrapping;
      t.repeat.set(x, y);
      t.anisotropy = 8;
      if (srgb) t.colorSpace = THREE.SRGBColorSpace;
      return t;
    };
    const arm = map("arm");
    return new THREE.MeshStandardMaterial({ map: map("diff", true), normalMap: map("nor"), roughnessMap: arm });
  };

  const model = async (id, parent, height, position, turn = 0) => {
    const { scene: object } = await patiently(() => gltf.loadAsync(`${base}/models/${id}.glb`));
    let box = new THREE.Box3().setFromObject(object);
    object.scale.multiplyScalar(height / (box.max.y - box.min.y));
    box = new THREE.Box3().setFromObject(object);
    const c = box.getCenter(new THREE.Vector3());
    object.position.sub(new THREE.Vector3(c.x, box.min.y, c.z));
    object.traverse((node) => { if (node.isMesh) node.castShadow = node.receiveShadow = true; });
    const holder = new THREE.Group().add(object);
    holder.position.set(...position);
    holder.rotation.y = turn;
    parent.add(holder);
    return holder;
  };

  const add = (parent, geometry, material, position = [0, 0, 0], turn = [0, 0, 0]) => {
    const mesh = new THREE.Mesh(geometry, material);
    mesh.position.set(...position);
    mesh.rotation.set(...turn);
    mesh.castShadow = mesh.receiveShadow = true;
    parent.add(mesh);
    return mesh;
  };

  const box = (parent, size, position, material, radius = 0) =>
    add(parent, radius ? new RoundedBoxGeometry(...size, 3, radius) : new THREE.BoxGeometry(...size), material, position);

  const glow = (parent, color, power, position, reach = 3) => {
    const light = new THREE.PointLight(color, power, reach, 2);
    light.position.set(...position);
    parent.add(light);
    return light;
  };

  /** Turns on a desk lamp: the light starts under its shade, with the beam one sees in the air of a dark room. */
  const lit = (holder, { color, power, target, haze, angle = 0.62 }) => {
    holder.updateWorldMatrix(true, true);
    const top = new THREE.Box3().setFromObject(holder);
    const shade = new THREE.Box3();
    const p = new THREE.Vector3();
    holder.traverse((node) => {
      const at = node.isMesh && node.geometry.attributes.position;
      if (!at) return;
      for (let i = 0; i < at.count; i += 5) if (p.fromBufferAttribute(at, i).applyMatrix4(node.matrixWorld).y > top.max.y - (top.max.y - top.min.y) * 0.17) shade.expandByPoint(p);
    });
    const from = shade.getCenter(new THREE.Vector3());
    const to = new THREE.Vector3(...target);
    const way = to.clone().sub(from).normalize();
    from.addScaledVector(way, 0.045);
    const light = new THREE.SpotLight(color, power, 3.6, angle, 0.85, 1.8);
    light.position.copy(from);
    light.target.position.copy(to);
    light.castShadow = true;
    light.shadow.mapSize.set(small ? 1024 : 2048, small ? 1024 : 2048);
    light.shadow.bias = -0.0004;
    light.shadow.normalBias = 0.01;
    light.shadow.camera.near = 0.05;
    const bulb = new THREE.Mesh(new THREE.SphereGeometry(0.02, 16, 12), new THREE.MeshBasicMaterial({ color: new THREE.Color(color).multiplyScalar(3) }));
    bulb.position.copy(from);
    scene.add(light, light.target, bulb);
    const long = from.distanceTo(to);
    const cone = new THREE.Mesh(new THREE.CylinderGeometry(0.035, Math.tan(angle * 0.62) * long, long, 40, 1, true), new THREE.ShaderMaterial({
      transparent: true, depthWrite: false, side: THREE.DoubleSide, blending: THREE.AdditiveBlending,
      uniforms: { tint: { value: new THREE.Color(color) }, power: { value: haze } },
      vertexShader: "varying vec2 at; varying float edge; void main() { at = uv; vec4 seen = modelViewMatrix * vec4(position, 1.); edge = abs(dot(normalize(normalMatrix * normal), normalize(-seen.xyz))); gl_Position = projectionMatrix * seen; }",
      fragmentShader: "varying vec2 at; varying float edge; uniform vec3 tint; uniform float power; void main() { gl_FragColor = vec4(tint, pow(max(at.y, 0.), 1.6) * pow(max(edge, 0.), 1.5) * power); }",
    }));
    cone.position.copy(from).lerp(to, 0.5);
    cone.quaternion.setFromUnitVectors(new THREE.Vector3(0, -1, 0), way);
    cone.renderOrder = 2;
    scene.add(cone);
    return light;
  };

  return { jobs, surface, model, add, box, glow, lit };
}
