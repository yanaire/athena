import * as THREE from "three";

export type Face = { first: number; last: number };
export type PickMode = "face" | "edge";
export type Mark = {
  point: number[];
  part: number;
  face: number;
  surface: "mesh" | "cad";
  mode: PickMode;
  edge?: number[][];
};
const rounded = (v: THREE.Vector3) => v.toArray().map((x) => Number(x.toPrecision(7)));

export function boundary(geometry: THREE.BufferGeometry, face: Face) {
  const index = geometry.index;
  const positions = geometry.getAttribute("position");
  const edges = new Map<string, [number, number]>();
  const add = (a: number, b: number) => {
    const key = a < b ? a + "," + b : b + "," + a;
    if (edges.has(key)) edges.delete(key);
    else edges.set(key, [a, b]);
  };
  const id = (i: number) => (index ? index.getX(i) : i);
  const last = Math.min(face.last, Math.floor((index?.count ?? positions.count) / 3) - 1);
  for (let i = Math.max(face.first, 0); i <= last; i++) {
    const a = id(3 * i),
      b = id(3 * i + 1),
      c = id(3 * i + 2);
    add(a, b);
    add(b, c);
    add(c, a);
  }
  const vertex = (i: number) => new THREE.Vector3().fromBufferAttribute(positions, i);
  return Array.from(edges.values(), ([a, b]) => new THREE.Line3(vertex(a), vertex(b)));
}

export function nearest(segments: THREE.Line3[], p: THREE.Vector3) {
  let best: THREE.Line3 | undefined;
  let distance = Infinity;
  const target = new THREE.Vector3(),
    point = new THREE.Vector3();
  for (const edge of segments) {
    edge.closestPointToPoint(p, true, target);
    const d = target.distanceToSquared(p);
    if (d < distance) {
      distance = d;
      best = edge;
      point.copy(target);
    }
  }
  return best ? { point, edge: best } : undefined;
}

export function measurement(
  scene: THREE.Scene,
  group: THREE.Group,
  camera: THREE.Camera,
  faces: (Face[] | undefined)[],
  radius: number,
  draw: () => void,
) {
  const ray = new THREE.Raycaster();
  const overlays = new THREE.Group();
  overlays.position.copy(group.position);
  scene.add(overlays);
  const handles = new THREE.SphereGeometry(radius * 0.018, 14, 10);
  const marker = new THREE.MeshBasicMaterial({
    color: 0xe65103,
    depthTest: false,
    depthWrite: false,
    transparent: true,
  });
  const ink = new THREE.LineBasicMaterial({
    color: 0xe9640c,
    depthTest: false,
    depthWrite: false,
    transparent: true,
  });
  const lines: THREE.BufferGeometry[] = [];
  const positions: THREE.Vector3[] = [];
  const marks: Mark[] = [];
  function clear() {
    overlays.clear();
    for (const line of lines) line.dispose();
    lines.length = positions.length = marks.length = 0;
    draw();
  }
  function line(points: THREE.Vector3[]) {
    if (!points.length) return;
    const geometry = new THREE.BufferGeometry().setFromPoints(points);
    lines.push(geometry);
    const stroke = new THREE.LineSegments(geometry, ink);
    stroke.renderOrder = 12;
    overlays.add(stroke);
  }
  function pick(x: number, y: number, mode: PickMode) {
    ray.setFromCamera(new THREE.Vector2(x, y), camera);
    const hit = ray.intersectObjects(group.children, false)[0];
    if (!hit || hit.faceIndex == null || !(hit.object instanceof THREE.Mesh)) return;
    const i = group.children.indexOf(hit.object);
    const triangle = hit.faceIndex;
    const index = faces[i]?.findIndex((f) => f.first <= triangle && triangle <= f.last) ?? -1;
    const face = faces[i]?.[index] ?? { first: triangle, last: triangle };
    const p = group.worldToLocal(hit.point.clone());
    const outline = boundary(hit.object.geometry, face);
    const snap = mode === "edge" ? nearest(outline, p) : undefined;
    if (mode === "edge" && !snap) return;
    if (positions.length === 2) clear();
    const point = snap?.point ?? p;
    const segments = snap ? [snap.edge] : outline;
    line(segments.flatMap((edge) => [edge.start, edge.end]));
    const handle = new THREE.Mesh(handles, marker);
    handle.position.copy(point);
    handle.renderOrder = 14;
    overlays.add(handle);
    positions.push(point);
    marks.push({
      mode,
      part: i + 1,
      face: (index < 0 ? triangle : index) + 1,
      surface: index < 0 ? "mesh" : "cad",
      point: rounded(point),
      ...(snap ? { edge: [rounded(snap.edge.start), rounded(snap.edge.end)] } : {}),
    });
    const distance = positions.length === 2 ? positions[0]!.distanceTo(point) : undefined;
    if (distance !== undefined) line(positions);
    draw();
    return { marks: [...marks], distance };
  }
  return {
    pick,
    clear,
    dispose() {
      clear();
      scene.remove(overlays);
      handles.dispose();
      marker.dispose();
      ink.dispose();
    },
  };
}
