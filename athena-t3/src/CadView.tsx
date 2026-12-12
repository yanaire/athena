import { observeResize } from "~/lib/observeResize";
import { useEffect, useRef, useState } from "react";
import { useGT, useLocale } from "gt-react";
import { Box, Grid3X3, Minus, Plus, RotateCcw, Waypoints, Ruler, X } from "lucide-react";
import * as THREE from "three";
import { STLLoader } from "three/addons/loaders/STLLoader.js";
import { OrbitControls } from "three/addons/controls/OrbitControls.js";
import { Button } from "../ui/button";
import { Spinner } from "../ui/spinner";
import { extension } from "./library";
import { measurement, type Face, type Mark, type PickMode } from "./cadMeasure";
import type { Excerpt } from "./Source";

interface Part {
  attributes: { position: { array: number[] }; normal?: { array: number[] } };
  index: { array: number[] };
  brep_faces?: Face[];
  color?: [number, number, number];
}
function readSolid(buffer: ArrayBuffer, ext: string, signal: AbortSignal) {
  return new Promise<Part[]>((resolve, reject) => {
    const worker = new Worker("/athena-occt/occt-import-js-worker.js");
    function close() {
      worker.terminate();
      clearTimeout(timeout);
      signal.removeEventListener("abort", fail);
    }
    function fail() {
      close();
      reject(new Error("CAD import failed"));
    }
    const timeout = setTimeout(fail, 45000);
    signal.addEventListener("abort", fail, { once: true });
    worker.onerror = fail;
    worker.onmessageerror = fail;
    worker.onmessage = ({ data }: { data: { success: boolean; meshes: Part[] } }) => {
      if (!data.success || !data.meshes.length) return fail();
      close();
      resolve(data.meshes);
    };
    const format = ext === "stp" ? "step" : ext === "igs" ? "iges" : ext;
    worker.postMessage(
      { format, buffer: new Uint8Array(buffer), params: { linearUnit: "millimeter" } },
      [buffer],
    );
  });
}
async function meshes(blob: Blob, ext: string, signal: AbortSignal) {
  const bytes = await blob.arrayBuffer();
  signal.throwIfAborted();
  if (ext === "stl") {
    const count = bytes.byteLength >= 84 ? new DataView(bytes).getUint32(80, true) : 0;
    if (
      count * 50 + 84 !== bytes.byteLength &&
      !/^\s*solid\b/i.test(new TextDecoder().decode(bytes.slice(0, 64)))
    )
      throw new Error("Invalid STL");
    return [{ geometry: new STLLoader().parse(bytes), color: undefined, faces: undefined }];
  }
  const parts = await readSolid(bytes, ext, signal);
  return parts.map(({ attributes, index, color, brep_faces }) => {
    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute(
      "position",
      new THREE.Float32BufferAttribute(attributes.position.array, 3),
    );
    if (attributes.normal)
      geometry.setAttribute("normal", new THREE.Float32BufferAttribute(attributes.normal.array, 3));
    geometry.setIndex(index.array);
    if (!attributes.normal) geometry.computeVertexNormals();
    return { geometry, color, faces: brep_faces };
  });
}
function mount(host: HTMLDivElement, parts: Awaited<ReturnType<typeof meshes>>) {
  const group = new THREE.Group();
  let triangles = 0;
  const materials = parts.map(({ geometry, color }) => {
    triangles += (geometry.index?.count ?? geometry.getAttribute("position").count) / 3;
    const material = new THREE.MeshStandardMaterial({
      color: color ? new THREE.Color(...color) : 0x8abcd5,
      roughness: 0.52,
      metalness: 0.22,
      side: THREE.DoubleSide,
    });
    group.add(new THREE.Mesh(geometry, material));
    return material;
  });
  const bounds = new THREE.Box3().setFromObject(group);
  const size = bounds.getSize(new THREE.Vector3());
  const radius = size.length() / 2;
  if (!triangles || !Number.isFinite(radius) || radius <= 0) throw new Error("Empty mesh");
  group.position.copy(bounds.getCenter(new THREE.Vector3())).negate();
  const scene = new THREE.Scene();
  const camera = new THREE.OrthographicCamera(-1, 1, 1, -1, radius / 1000, radius * 100);
  camera.up.set(0, 0, 1);
  const renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true });
  renderer.setPixelRatio(Math.min(2, devicePixelRatio));
  renderer.domElement.style.touchAction = "none";
  host.append(renderer.domElement);
  const controls = new OrbitControls(camera, renderer.domElement);
  controls.minZoom = 0.15;
  controls.maxZoom = 18;
  const grid = new THREE.GridHelper(radius * 5, 30, 0x798ea3, 0x758298);
  grid.rotation.x = Math.PI / 2;
  grid.position.z = -size.z / 2 - radius * 0.01;
  grid.material.transparent = true;
  grid.material.opacity = 0.26;
  const key = new THREE.DirectionalLight(0xffffff, 2.65);
  key.position.set(-3, -4, 7);
  const rim = new THREE.DirectionalLight(0xceedff, 1.7);
  rim.position.set(5, 3, 2);
  scene.add(group, grid, new THREE.HemisphereLight(0xf3fbff, 0x99a7bd, 1.48), key, rim);
  const draw = () => renderer.render(scene, camera);
  const resize = () => {
    const width = host.clientWidth,
      height = host.clientHeight;
    if (!width || !height) return;
    const unit = (radius * 1.18) / Math.min(width, height);
    camera.left = -width * unit;
    camera.right = width * unit;
    camera.top = height * unit;
    camera.bottom = -height * unit;
    camera.updateProjectionMatrix();
    renderer.setSize(width, height);
    draw();
  };
  function reset() {
    controls.target.set(0, 0, 0);
    camera.position
      .set(3, -4, 3)
      .normalize()
      .multiplyScalar(5 * radius);
    camera.zoom = 1;
    controls.update();
    resize();
  }
  function zoom(factor: number) {
    camera.zoom = THREE.MathUtils.clamp(camera.zoom * factor, controls.minZoom, controls.maxZoom);
    camera.updateProjectionMatrix();
    draw();
  }
  reset();
  controls.addEventListener("change", draw);
  const stopObserving = observeResize(host, resize);
  const tools = measurement(
    scene,
    group,
    camera,
    parts.map((p) => p.faces),
    radius,
    draw,
  );
  return {
    tools,
    triangles,
    dimensions: size
      .toArray()
      .map((n) => Number(n.toPrecision(5)))
      .join(" × "),
    reset,
    zoom,
    setWire(value: boolean) {
      for (const m of materials) m.wireframe = value;
      draw();
    },
    setGrid(value: boolean) {
      grid.visible = value;
      draw();
    },
    destroy() {
      stopObserving();
      tools.dispose();
      controls.dispose();
      grid.dispose();
      for (const part of parts) part.geometry.dispose();
      for (const m of materials) m.dispose();
      renderer.dispose();
      renderer.domElement.remove();
    },
  };
}

export default function CadView({
  blob,
  name,
  select,
}: {
  blob: Blob;
  name: string;
  select: (excerpt: Excerpt | undefined) => void;
}) {
  const host = useRef<HTMLDivElement>(null);

  const [info, setInfo] = useState<ReturnType<typeof mount> | null>();
  const [wire, setWire] = useState(false);
  const [grid, setGrid] = useState(true);
  const gt = useGT();
  const ko = useLocale().startsWith("ko");
  const ext = extension(name);
  const unit = /^(step|stp|iges|igs)$/.test(ext) ? "mm" : undefined;
  const [mode, choose] = useState<PickMode>();
  const [marks, mark] = useState<Mark[]>([]);
  const [distance, measure] = useState<number>();
  const start = useRef<[number, number] | null>(null);
  const [cursor, move] = useState({ x: 0, y: 0 });
  const clear = () => {
    info?.tools.clear();
    mark([]);
    measure(undefined);
    select(undefined);
  };
  const pick = (x: number, y: number) => {
    if (!mode || !info) return;
    const result = info.tools.pick(x, y, mode);
    if (!result) return;
    const length =
      result.distance === undefined ? undefined : Number(result.distance.toPrecision(6));
    mark(result.marks);
    measure(length);
    select({
      text: [
        (ko ? "메시 외곽 치수 " : "Mesh bounds ") +
          info.dimensions +
          " " +
          (unit ?? gt`Unit unspecified`),
        ...result.marks.map((m, i) =>
          [
            (i === 0 ? "A" : "B") + " (" + m.point.join(", ") + ")",
            (ko ? "부품 " : "Part ") + m.part,
            (m.surface === "cad" ? gt`Face` : gt`Triangle`) + " " + m.face,
            m.edge
              ? gt`Nearest edge` + " " + m.edge.map((p) => "(" + p.join(", ") + ")").join(" → ")
              : "",
          ]
            .filter(Boolean)
            .join(" · "),
        ),
        length === undefined ? "" : gt`Distance` + " ≈ " + length + " " + (unit ?? gt`model units`),
      ]
        .filter(Boolean)
        .join("\n"),
    });
  };
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- WebGL and the solid importer belong to this visible pane only.
  useEffect(() => {
    const controller = new AbortController();
    const el = host.current!;
    let view: ReturnType<typeof mount> | undefined;
    void meshes(blob, ext, controller.signal)
      .then((parts) => {
        if (controller.signal.aborted) return;
        view = mount(el, parts);
        setInfo(view);
      })
      .catch(() => {
        if (!controller.signal.aborted) setInfo(null);
      });
    return () => {
      controller.abort();
      view?.destroy();
    };
  }, [blob, ext]);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="relative min-h-0 flex-1 overflow-hidden bg-linear-to-b from-background to-muted">
        <div
          className={
            mode
              ? "absolute inset-0 cursor-crosshair"
              : "absolute inset-0 cursor-grab active:cursor-grabbing"
          }
          ref={host}
          tabIndex={mode ? 0 : -1}
          onDoubleClick={() => {
            if (!mode) info?.reset();
          }}
          onPointerDown={(e) => {
            start.current = e.button === 0 ? [e.clientX, e.clientY] : null;
          }}
          onPointerCancel={() => {
            start.current = null;
          }}
          onPointerUp={(e) => {
            const down = start.current;
            start.current = null;
            if (!mode || !down || Math.hypot(e.clientX - down[0], e.clientY - down[1]) > 4) return;
            const rect = e.currentTarget.getBoundingClientRect();
            pick(
              ((e.clientX - rect.left) * 2) / rect.width - 1,
              1 - ((e.clientY - rect.top) * 2) / rect.height,
            );
          }}
          onKeyDown={(e) => {
            if (!mode) return;
            const step = e.shiftKey ? 0.01 : 0.08;
            const { x, y } = cursor;
            const bound = (value: number) => Math.min(1, Math.max(-1, value));
            if (e.key === "ArrowLeft") move({ x: bound(x - step), y });
            else if (e.key === "ArrowRight") move({ x: bound(x + step), y });
            else if (e.key === "ArrowUp") move({ x, y: bound(y + step) });
            else if (e.key === "ArrowDown") move({ x, y: bound(y - step) });
            else if (e.key === "Enter" || e.key === " ") pick(x, y);
            else return;
            e.preventDefault();
            e.stopPropagation();
          }}
          role={mode ? "application" : "img"}
          aria-label={name}
        />
        {mode && (
          <span
            aria-hidden
            className="pointer-events-none absolute size-3 -translate-x-1/2 -translate-y-1/2 rounded-full border border-primary bg-background/30"
            style={{ left: (cursor.x + 1) * 50 + "%", top: (1 - cursor.y) * 50 + "%" }}
          />
        )}
        {info === undefined ? (
          <div className="absolute inset-0 grid place-items-center">
            <Spinner size="lg" />
          </div>
        ) : info === null ? (
          <div
            className="absolute inset-0 grid place-items-center px-6 text-center text-sm"
            role="alert"
          >
            {gt`Cannot open model. Check the file and WebGL 2 support.`}
          </div>
        ) : (
          <div className="absolute bottom-3 left-1/2 flex -translate-x-1/2 gap-1 rounded-xl border border-border/50 bg-background/95 p-1 shadow-md">
            {(
              [
                [Minus, gt`Zoom out`, () => info?.zoom(0.8), undefined],
                [Plus, gt`Zoom in`, () => info?.zoom(1.25), undefined],
                [
                  Waypoints,
                  gt`Wireframe`,
                  () => {
                    setWire(!wire);
                    info?.setWire(!wire);
                  },
                  wire,
                ],
                [
                  Grid3X3,
                  gt`Grid`,
                  () => {
                    setGrid(!grid);
                    info?.setGrid(!grid);
                  },
                  grid,
                ],
                [
                  Ruler,
                  gt`Measure distance`,
                  () => {
                    clear();
                    choose(mode ? undefined : "face");
                  },
                  !!mode,
                ],
                [
                  RotateCcw,
                  gt`Reset view`,
                  () => {
                    clear();
                    info?.reset();
                  },
                  undefined,
                ],
              ] as const
            ).map(([Icon, label, action, pressed]) => (
              <Button
                key={label}
                aria-label={label}
                title={label}
                aria-pressed={pressed}
                variant={pressed ? "secondary" : "ghost"}
                size="icon-sm"
                onClick={action}
              >
                <Icon />
              </Button>
            ))}
          </div>
        )}
      </div>
      {info && (
        <div className="space-y-2 p-3 text-xs">
          <div className="flex flex-wrap items-center gap-2 font-mono">
            <Box className="size-3.5" />
            {info.dimensions}
            {unit ? " mm" : " · " + gt`Unit unspecified`}
            <span className="ml-auto text-muted-foreground">
              {info.triangles.toLocaleString()} {gt`triangles`}
            </span>
          </div>
          {mode ? (
            <div className="space-y-2">
              <div className="flex flex-wrap items-center gap-1">
                <Button
                  variant={mode === "face" ? "secondary" : "ghost"}
                  size="compact"
                  onClick={() => choose("face")}
                  aria-pressed={mode === "face"}
                >{gt`Face`}</Button>
                <Button
                  variant={mode === "edge" ? "secondary" : "ghost"}
                  size="compact"
                  onClick={() => choose("edge")}
                  aria-pressed={mode === "edge"}
                >{gt`Nearest edge`}</Button>
                <Button
                  variant="ghost"
                  size="icon-xs"
                  onClick={clear}
                  aria-label={gt`Clear selection`}
                >
                  <X />
                </Button>
                {distance !== undefined && (
                  <strong className="ml-auto tabular-nums">
                    {gt`Distance`} ≈ {distance} {unit ?? gt`model units`}
                  </strong>
                )}
              </div>
              <div role="status" className="break-words text-muted-foreground">
                {marks.length < 2
                  ? gt`Choose two points on the mesh. Use arrow keys and Enter or click the model.`
                  : gt`Approximate mesh distance. Use in chat includes both points.`}
              </div>
              {marks.map((m, i) => (
                <p
                  key={[m.part, m.face, m.point.join(","), i === 0 ? "A" : "B"].join("/")}
                  className="font-mono text-2xs select-text"
                >
                  {i + 1} · {m.surface === "cad" ? gt`Face` : gt`Triangle`} {m.face} · (
                  {m.point.join(", ")})
                </p>
              ))}
            </div>
          ) : (
            <p className="text-muted-foreground">
              {gt`Drag to rotate · Right-drag to pan · Scroll to zoom`}
            </p>
          )}
        </div>
      )}
    </div>
  );
}
