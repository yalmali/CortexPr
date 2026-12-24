import { useEffect, useRef, useState, type MutableRefObject } from 'react';
import * as THREE from 'three';
import { OrbitControls } from 'three/examples/jsm/controls/OrbitControls.js';
import { EffectComposer } from 'three/examples/jsm/postprocessing/EffectComposer.js';
import { RenderPass } from 'three/examples/jsm/postprocessing/RenderPass.js';
import { UnrealBloomPass } from 'three/examples/jsm/postprocessing/UnrealBloomPass.js';
import { OutputPass } from 'three/examples/jsm/postprocessing/OutputPass.js';
import { useI18n } from '../i18n';
import { FLOW_COLOR, REGIONS, REGION_ANCHOR, REGION_COLOR, relationColor, statusTone } from '../theme';
import type { GraphEdge, GraphNode, Region } from '../types';
import { clamp, normalizeError } from '../utils';

export interface SceneLabels {
  regionNames: Record<Region, string>;
  kindName: (kind: string) => string;
  statusName: (status: string) => string;
  codeMeta: (lang: string, lines: number, symbols: number) => string;
  fileCount: (count: number) => string;
  memoryCount: (count: number) => string;
}

export interface BrainSceneProps {
  nodes: GraphNode[];
  edges: GraphEdge[];
  selectedId: string | null;
  hiddenRegions: Set<Region>;
  showSemantic: boolean;
  showLabels: boolean;
  autoRotate: boolean;
  highlightIds: Set<string> | null;
  labels: SceneLabels;
  focusNonce: number;
  resetNonce: number;
  /** Both mode: frame a linked memory + module pair in the area left of the Inspector. */
  framePair?: [string, string] | null;
  /** Links shown only while one of their ends is hovered or focused. */
  lensEdges?: GraphEdge[];
  /** Lets list rows outside the canvas highlight a node without a re-render. */
  hoverRef?: MutableRefObject<((id: string | null) => void) | null>;
  panelLabelledBy?: string;
  onSelect: (id: string | null) => void;
  onAutoRotatePause: () => void;
}

// ---------------------------------------------------------------------------
// Constants & pure helpers
// ---------------------------------------------------------------------------

const HOME_POS = new THREE.Vector3(0.26, 0.38, 3.42);
const HOME_TARGET = new THREE.Vector3(0, -0.03, -0.06);
const INTRO_POS = new THREE.Vector3(1.72, 1.12, 5.45);
const FOV = 40;

const TONE_COLOR: Record<string, string> = {
  success: '#34d399',
  danger: '#fb7185',
  warn: '#fbbf24',
  cyan: '#22d3ee',
  violet: '#a78bfa',
  info: '#60a5fa',
  muted: '#8b94b0',
  neutral: '#8b94b0',
};

function easeInOutCubic(t: number): number {
  return t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
}

function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const BRAIN_VERT = /* glsl */ `
  uniform float uTime;
  uniform float uPixelRatio;
  uniform float uOpacity;
  attribute float aSize;
  attribute vec3 aColor;
  attribute float aSeed;
  varying vec3 vColor;
  varying float vAlpha;
  void main() {
    vec3 p = position;
    float breath = 1.0 + 0.013 * sin(uTime * 0.8 + aSeed * 6.2831) + 0.007 * sin(uTime * 0.45 + p.y * 2.4);
    p *= breath;
    vec4 mv = modelViewMatrix * vec4(p, 1.0);
    gl_Position = projectionMatrix * mv;
    float twinkle = 0.62 + 0.38 * sin(uTime * 1.15 + aSeed * 43.0);
    gl_PointSize = aSize * uPixelRatio * (4.2 / max(0.6, -mv.z));
    vColor = aColor;
    vAlpha = uOpacity * (0.5 + 0.5 * twinkle);
  }
`;

const BRAIN_FRAG = /* glsl */ `
  varying vec3 vColor;
  varying float vAlpha;
  void main() {
    vec2 uv = gl_PointCoord - 0.5;
    float d = length(uv);
    if (d > 0.5) discard;
    float a = smoothstep(0.5, 0.03, d);
    float core = smoothstep(0.22, 0.0, d);
    gl_FragColor = vec4(vColor + vec3(core * 0.2), a * vAlpha);
  }
`;

const HALO_VERT = /* glsl */ `
  uniform float uTime;
  uniform float uPixelRatio;
  attribute float aSize;
  attribute float aAlpha;
  attribute float aSeed;
  attribute vec3 aColor;
  varying vec3 vColor;
  varying float vAlpha;
  void main() {
    vec4 mv = modelViewMatrix * vec4(position, 1.0);
    gl_Position = projectionMatrix * mv;
    float pulse = 0.88 + 0.12 * sin(uTime * 2.1 + aSeed * 23.0);
    gl_PointSize = aSize * pulse * uPixelRatio * (4.2 / max(0.6, -mv.z));
    vColor = aColor;
    vAlpha = aAlpha;
  }
`;

const HALO_FRAG = /* glsl */ `
  varying vec3 vColor;
  varying float vAlpha;
  void main() {
    vec2 uv = gl_PointCoord - 0.5;
    float d = length(uv);
    if (d > 0.5) discard;
    float core = smoothstep(0.5, 0.0, d);
    float glow = pow(core, 2.5) * 0.48 + pow(core, 6.0) * 0.55;
    gl_FragColor = vec4(vColor + vec3(pow(core, 9.0) * 0.22), glow * vAlpha);
  }
`;

const PULSE_VERT = /* glsl */ `
  uniform float uTime;
  uniform float uPixelRatio;
  attribute vec3 aControl;
  attribute vec3 aEnd;
  attribute vec3 aColor;
  attribute float aPhase;
  attribute float aSpeed;
  attribute float aSize;
  varying vec3 vColor;
  varying float vAlpha;
  void main() {
    float t = fract(aPhase + uTime * aSpeed);
    float u = 1.0 - t;
    vec3 p = u * u * position + 2.0 * u * t * aControl + t * t * aEnd;
    vec4 mv = modelViewMatrix * vec4(p, 1.0);
    gl_Position = projectionMatrix * mv;
    float edgeFade = smoothstep(0.0, 0.12, t) * smoothstep(1.0, 0.86, t);
    gl_PointSize = aSize * uPixelRatio * edgeFade * (5.0 / max(0.6, -mv.z));
    vColor = aColor;
    vAlpha = edgeFade;
  }
`;

const PULSE_FRAG = /* glsl */ `
  varying vec3 vColor;
  varying float vAlpha;
  void main() {
    vec2 uv = gl_PointCoord - 0.5;
    float d = length(uv);
    if (d > 0.5) discard;
    float a = smoothstep(0.5, 0.0, d);
    gl_FragColor = vec4(vColor + vec3(0.08), a * a * vAlpha);
  }
`;

interface CloudData {
  positions: Float32Array;
  colors: Float32Array;
  sizes: Float32Array;
  seeds: Float32Array;
}

/** Procedural glowing brain silhouette: two hemispheres, cerebellum, brainstem. */
function buildBrainCloud(): CloudData {
  const rand = mulberry32(20261218);
  const positions: number[] = [];
  const colors: number[] = [];
  const sizes: number[] = [];
  const seeds: number[] = [];

  const deepBlue = new THREE.Color('#2f5df0');
  const violet = new THREE.Color('#7a5cff');
  const cyan = new THREE.Color('#25b8f5');
  const magenta = new THREE.Color('#a855f7');
  const tmp = new THREE.Color();

  const push = (x: number, y: number, z: number, c: THREE.Color, size: number) => {
    positions.push(x, y, z);
    colors.push(c.r, c.g, c.b);
    sizes.push(size);
    seeds.push(rand());
  };

  // --- cerebrum: two folded hemispheres
  for (const side of [-1, 1]) {
    const count = 1020;
    for (let i = 0; i < count; i++) {
      const u = rand() * 2 - 1;
      const th = rand() * Math.PI * 2;
      const sp = Math.sqrt(Math.max(0, 1 - u * u));
      const dx = sp * Math.cos(th);
      const dy = u;
      const dz = sp * Math.sin(th);
      const fold =
        1 +
        0.042 * Math.sin(6.1 * (dx + dz) + 2.1 * dy) * Math.cos(5.2 * (dy - dz * 0.55)) +
        0.026 * Math.sin(7.8 * dz + 3.1 * dx);
      const interior = rand() < 0.12 ? 0.82 + rand() * 0.1 : 0.9 + rand() * 0.1;
      const r = interior * fold;
      let x = dx * 0.8 * r;
      const rawY = dy * 0.6 * r;
      let y = rawY < -0.2 ? -0.2 + (rawY + 0.2) * 0.72 : rawY;
      const z = dz * 0.93 * r * (0.98 + 0.04 * rand());
      x = side * (0.045 + Math.abs(x) * 0.94);
      y += 0.14;
      const lift = clamp(0.5 + side * dx * 0.42 + dz * 0.28, 0, 1);
      tmp.copy(deepBlue).lerp(violet, lift);
      if (rand() < 0.14) tmp.lerp(cyan, 0.35);
      if (rand() < 0.06) tmp.lerp(magenta, 0.5);
      const spark = rand() < 0.045;
      push(
        x,
        y,
        z - 0.02,
        tmp.clone().multiplyScalar(0.85 + 0.45 * rand()),
        spark ? 2.1 + rand() * 0.7 : 0.95 + rand() * 0.85,
      );
    }
  }

  // --- cerebellum: two foliated lobes under the occipital area
  for (const side of [-1, 1]) {
    const cx = side * 0.27;
    const cy = -0.53;
    const cz = -0.66;
    for (let i = 0; i < 140; i++) {
      const u = rand() * 2 - 1;
      const th = rand() * Math.PI * 2;
      const sp = Math.sqrt(Math.max(0, 1 - u * u));
      const dx = sp * Math.cos(th);
      const dy = u;
      const dz = sp * Math.sin(th);
      const folia = 1 + 0.055 * Math.sin(17 * dy + 1.1);
      const r = (0.9 + 0.1 * rand()) * folia;
      tmp.copy(deepBlue).lerp(violet, 0.5 + 0.35 * rand());
      push(cx + dx * 0.27 * r, cy + dy * 0.2 * r, cz + dz * 0.3 * r, tmp.multiplyScalar(0.9), 1.0 + rand() * 0.75);
    }
  }

  // --- brainstem: tapered tube
  for (let i = 0; i < 130; i++) {
    const t = rand();
    const ang = rand() * Math.PI * 2;
    const rad = (0.06 + 0.042 * (1 - t)) * (0.82 + 0.3 * rand());
    const x = Math.cos(ang) * rad;
    const y = -0.27 - t * 0.58;
    const z = -0.3 - t * 0.12 + Math.sin(ang) * rad * 0.85;
    tmp.copy(violet).lerp(deepBlue, 0.35 + 0.4 * rand()).multiplyScalar(0.8);
    push(x, y, z, tmp, 1.0 + rand() * 0.7);
  }

  return {
    positions: new Float32Array(positions),
    colors: new Float32Array(colors),
    sizes: new Float32Array(sizes),
    seeds: new Float32Array(seeds),
  };
}

// ---------------------------------------------------------------------------
// Atmosphere helpers
// ---------------------------------------------------------------------------

/** Deterministic wide starfield behind the brain for depth and parallax. */
function buildStarfield(): CloudData {
  const rand = mulberry32(20261220);
  const count = 520;
  const positions = new Float32Array(count * 3);
  const colors = new Float32Array(count * 3);
  const sizes = new Float32Array(count);
  const seeds = new Float32Array(count);
  const palette = [
    new THREE.Color('#8b5cf6'),
    new THREE.Color('#22d3ee'),
    new THREE.Color('#60a5fa'),
    new THREE.Color('#f0abfc'),
    new THREE.Color('#e2e8f0'),
  ];
  const c = new THREE.Color();
  for (let i = 0; i < count; i++) {
    const r = 2.15 + rand() * 5.4;
    const u = rand() * 2 - 1;
    const th = rand() * Math.PI * 2;
    const sp = Math.sqrt(Math.max(0, 1 - u * u));
    positions[i * 3] = sp * Math.cos(th) * r;
    positions[i * 3 + 1] = u * r * 0.74;
    positions[i * 3 + 2] = sp * Math.sin(th) * r;
    c.copy(palette[Math.floor(rand() * palette.length)]).multiplyScalar(0.34 + rand() * 0.42);
    colors[i * 3] = c.r;
    colors[i * 3 + 1] = c.g;
    colors[i * 3 + 2] = c.b;
    sizes[i] = 0.62 + rand() * 1.05;
    seeds[i] = rand();
  }
  return { positions, colors, sizes, seeds };
}

/** Sparse, deterministic local connections between nearby brain-cloud points. */
function buildBrainWeb(cloud: CloudData): { positions: Float32Array; colors: Float32Array } | null {
  const count = cloud.positions.length / 3;
  if (count < 2) return null;
  const rand = mulberry32(20261221);
  const positions: number[] = [];
  const colors: number[] = [];
  const maxLines = 190;
  const maxDist = 0.24;
  let tries = 0;
  while (positions.length / 6 < maxLines && tries < maxLines * 45) {
    tries++;
    const i = Math.floor(rand() * count);
    const j = Math.floor(rand() * count);
    if (i === j) continue;
    const ax = cloud.positions[i * 3];
    const ay = cloud.positions[i * 3 + 1];
    const az = cloud.positions[i * 3 + 2];
    const bx = cloud.positions[j * 3];
    const by = cloud.positions[j * 3 + 1];
    const bz = cloud.positions[j * 3 + 2];
    const d2 = (ax - bx) ** 2 + (ay - by) ** 2 + (az - bz) ** 2;
    if (d2 > maxDist * maxDist || d2 < 0.0006) continue;
    positions.push(ax, ay, az, bx, by, bz);
    for (const idx of [i, j]) {
      colors.push(
        cloud.colors[idx * 3] * 0.58,
        cloud.colors[idx * 3 + 1] * 0.58,
        cloud.colors[idx * 3 + 2] * 0.58,
      );
    }
  }
  return { positions: new Float32Array(positions), colors: new Float32Array(colors) };
}

/** Soft radial nebula sprite texture (generated locally, no image asset). */
function makeGlowTexture(): THREE.CanvasTexture {
  const canvas = document.createElement('canvas');
  canvas.width = 256;
  canvas.height = 256;
  const ctx = canvas.getContext('2d');
  if (ctx) {
    const g = ctx.createRadialGradient(128, 128, 0, 128, 128, 128);
    g.addColorStop(0, 'rgba(165, 180, 255, 0.9)');
    g.addColorStop(0.24, 'rgba(99, 102, 241, 0.36)');
    g.addColorStop(0.55, 'rgba(34, 211, 238, 0.12)');
    g.addColorStop(1, 'rgba(0, 0, 0, 0)');
    ctx.fillStyle = g;
    ctx.fillRect(0, 0, 256, 256);
  }
  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  return tex;
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

interface EngineCallbacks {
  onSelect: (id: string | null) => void;
  onAutoRotatePause: () => void;
  onError: (message: string) => void;
}

interface NodeLabel {
  id: string;
  el: HTMLButtonElement;
  nameEl: HTMLSpanElement;
  metaEl: HTMLSpanElement | null;
  badgeEl: HTMLSpanElement | null;
}

interface LabelRect {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

/** Labels kept in the DOM; at most `MAX_FILE_LABELS` of them are visible. */
const MAX_LABEL_ELEMENTS = 96;
const MAX_FILE_LABELS = 24;
/** Full frame rate is kept this long after the last movement or change. */
const ACTIVE_MS = 1200;

interface CameraTween {
  start: number;
  dur: number;
  fromPos: THREE.Vector3;
  toPos: THREE.Vector3;
  fromTarget: THREE.Vector3;
  toTarget: THREE.Vector3;
}

class BrainEngine {
  private container: HTMLDivElement;
  private cb: EngineCallbacks;
  private renderer: THREE.WebGLRenderer;
  private scene = new THREE.Scene();
  private camera: THREE.PerspectiveCamera;
  private controls: OrbitControls;
  private composer: EffectComposer;
  private bloomPass: UnrealBloomPass;
  private overlay: HTMLDivElement;
  private labelLayer: HTMLDivElement;
  private pointerClient = { x: -999, y: -999 };
  private readonly timer = new THREE.Timer();
  private elapsed = 0;
  private raf = 0;
  private disposed = false;
  private resizeObs: ResizeObserver;
  private width = 1;
  private height = 1;
  private maxPixelRatio = 1.75;
  private pixelRatio = 1.75;
  private frameAccum = 0;
  private frameCount = 0;
  private perfChecks = 0;
  private reducedMotion = false;

  // overlay DOM
  private regionEls = new Map<Region, HTMLDivElement>();
  private selectedChip: HTMLDivElement;
  private selectedChipDot: HTMLSpanElement;
  private selectedChipText: HTMLSpanElement;
  /** Measured once per selection so labels can stay clear of the chip. */
  private chipSize: [number, number] = [0, 0];
  private tooltip: HTMLDivElement;
  private tooltipDot: HTMLSpanElement;
  private tooltipMeta: HTMLDivElement;
  private tooltipTitle: HTMLDivElement;
  private tooltipStatus: HTMLSpanElement;

  // scene objects
  private brainPoints: THREE.Points;
  private brainUniforms: { uTime: { value: number }; uPixelRatio: { value: number }; uOpacity: { value: number } };
  private starPoints: THREE.Points;
  private starUniforms: { uTime: { value: number }; uPixelRatio: { value: number }; uOpacity: { value: number } };
  private brainWeb: THREE.LineSegments | null = null;
  private orbitRings: THREE.Mesh[] = [];
  private glowSprites: THREE.Sprite[] = [];
  private glowTexture: THREE.CanvasTexture | null = null;
  private pulsePoints: THREE.Points | null = null;
  private pulseUniforms: { uTime: { value: number }; uPixelRatio: { value: number } } | null = null;
  private neurons: THREE.InstancedMesh | null = null;
  private neuronGeo: THREE.BufferGeometry | null = null;
  private neuronMat: THREE.MeshBasicMaterial | null = null;
  private haloPoints: THREE.Points | null = null;
  private haloGeo: THREE.BufferGeometry | null = null;
  private haloMat: THREE.ShaderMaterial | null = null;
  private haloUniforms: { uTime: { value: number }; uPixelRatio: { value: number } } | null = null;
  private haloSizeAttr: THREE.BufferAttribute | null = null;
  private haloAlphaAttr: THREE.BufferAttribute | null = null;
  private haloColorAttr: THREE.BufferAttribute | null = null;
  private explicitLines: THREE.LineSegments | null = null;
  private codeLines: THREE.LineSegments | null = null;
  private semanticLines: THREE.LineSegments | null = null;
  private ring: THREE.Mesh | null = null;
  private ringMat: THREE.MeshBasicMaterial | null = null;
  private lensLines: THREE.LineSegments | null = null;
  private nodeLabels: NodeLabel[] = [];

  // graph state
  private nodes: GraphNode[] = [];
  private edges: GraphEdge[] = [];
  /** Links revealed only while one of their ends is hovered or focused. */
  private lensEdges: GraphEdge[] = [];
  private lensIds: Set<string> | null = null;
  private largestModule = 1;
  private nodeIndex = new Map<string, number>();
  private regionColors = new Map<string, THREE.Color>();
  private hiddenRegions = new Set<Region>();
  private highlightIds: Set<string> | null = null;
  private highlightHasCode = false;
  private selectedId: string | null = null;
  private hoveredId: string | null = null;
  private showSemantic = true;
  private showLabels = true;
  private autoRotate = false;
  private labels: SceneLabels | null = null;

  // interaction
  private dragging = false;
  private downX = 0;
  private downY = 0;
  private hoverDirty = false;
  private lastHoverPick = 0;
  /** Hover that came from a label or a list row instead of the canvas. */
  private hoverFromUi = false;
  private lastActive = 0;
  private lastRender = 0;
  private tween: CameraTween | null = null;
  private dummy = new THREE.Object3D();
  private tmpColor = new THREE.Color();
  private tmpNodeColor = new THREE.Color();
  private whiteColor = new THREE.Color(0xffffff);
  private fallbackColor = new THREE.Color('#8b94b0');
  private visibleFlags: boolean[] = [];
  /** Canvas-safe overlay rectangle excluding the navigator, header, dock and Inspector. */
  private safe = { left: 12, right: 12, top: 12, bottom: 12 };
  private avoidRects: LabelRect[] = [];
  /** Folder touched by the selected memory: its name always stays readable. */
  private linkedId: string | null = null;
  private safeCheckedAt = -1;

  constructor(container: HTMLDivElement, cb: EngineCallbacks) {
    this.container = container;
    this.cb = cb;
    this.reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;

    this.renderer = new THREE.WebGLRenderer({
      antialias: false,
      alpha: false,
      powerPreference: 'high-performance',
      stencil: false,
    });
    this.renderer.setClearColor(0x03040c, 1);
    this.renderer.toneMapping = THREE.NoToneMapping;
    this.maxPixelRatio = Math.min(1.75, window.devicePixelRatio || 1);
    this.pixelRatio = this.maxPixelRatio;
    this.renderer.setPixelRatio(this.pixelRatio);
    this.renderer.domElement.className = 'brain-canvas';
    this.renderer.domElement.setAttribute('aria-hidden', 'true');
    container.appendChild(this.renderer.domElement);

    this.camera = new THREE.PerspectiveCamera(FOV, 1, 0.1, 80);
    this.camera.position.copy(this.reducedMotion ? HOME_POS : INTRO_POS);

    this.controls = new OrbitControls(this.camera, this.renderer.domElement);
    this.controls.enableDamping = true;
    this.controls.dampingFactor = 0.07;
    this.controls.enablePan = false;
    this.controls.rotateSpeed = 0.58;
    this.controls.zoomSpeed = 0.75;
    this.controls.minDistance = 1.45;
    this.controls.maxDistance = 9;
    this.controls.autoRotateSpeed = 0.55;
    this.controls.target.copy(HOME_TARGET);
    this.controls.enabled = this.reducedMotion;
    this.controls.update();

    if (!this.reducedMotion) {
      this.tween = {
        start: performance.now(),
        dur: 2000,
        fromPos: INTRO_POS.clone(),
        toPos: HOME_POS.clone(),
        fromTarget: HOME_TARGET.clone(),
        toTarget: HOME_TARGET.clone(),
      };
    }

    // Overlay: region labels, selected chip, hover tooltip (HTML, no React re-renders).
    this.overlay = document.createElement('div');
    this.overlay.className = 'brain-overlay';
    container.appendChild(this.overlay);

    for (const region of REGIONS) {
      const el = document.createElement('div');
      el.className = 'brain-region-label';
      const dot = document.createElement('span');
      dot.className = 'brain-region-dot';
      dot.style.background = REGION_COLOR[region];
      dot.style.boxShadow = `0 0 8px ${REGION_COLOR[region]}`;
      const name = document.createElement('span');
      name.textContent = region;
      el.append(dot, name);
      this.overlay.appendChild(el);
      this.regionEls.set(region, el);
    }

    this.labelLayer = document.createElement('div');
    this.labelLayer.className = 'brain-node-labels';
    this.overlay.appendChild(this.labelLayer);

    this.selectedChip = document.createElement('div');
    this.selectedChip.className = 'brain-selected-chip';
    this.selectedChipDot = document.createElement('span');
    this.selectedChipDot.className = 'brain-selected-dot';
    this.selectedChipText = document.createElement('span');
    this.selectedChipText.className = 'brain-selected-text';
    this.selectedChip.append(this.selectedChipDot, this.selectedChipText);
    this.selectedChip.style.display = 'none';
    this.overlay.appendChild(this.selectedChip);

    this.tooltip = document.createElement('div');
    this.tooltip.className = 'brain-tooltip';
    const tooltipTop = document.createElement('div');
    tooltipTop.className = 'brain-tooltip-top';
    this.tooltipDot = document.createElement('span');
    this.tooltipDot.className = 'brain-tooltip-dot';
    const kindWrap = document.createElement('span');
    kindWrap.className = 'brain-tooltip-kind';
    this.tooltipMeta = document.createElement('div');
    this.tooltipMeta.className = 'brain-tooltip-meta';
    this.tooltipStatus = document.createElement('span');
    this.tooltipStatus.className = 'brain-tooltip-status';
    kindWrap.append(this.tooltipDot, this.tooltipMeta);
    tooltipTop.append(kindWrap, this.tooltipStatus);
    this.tooltipTitle = document.createElement('div');
    this.tooltipTitle.className = 'brain-tooltip-title';
    this.tooltip.append(tooltipTop, this.tooltipTitle);
    this.tooltip.style.display = 'none';
    this.overlay.appendChild(this.tooltip);

    // Brain point cloud (static geometry, breathing in the vertex shader).
    const cloud = buildBrainCloud();
    const cloudGeo = new THREE.BufferGeometry();
    cloudGeo.setAttribute('position', new THREE.BufferAttribute(cloud.positions, 3));
    cloudGeo.setAttribute('aColor', new THREE.BufferAttribute(cloud.colors, 3));
    cloudGeo.setAttribute('aSize', new THREE.BufferAttribute(cloud.sizes, 1));
    cloudGeo.setAttribute('aSeed', new THREE.BufferAttribute(cloud.seeds, 1));
    this.brainUniforms = {
      uTime: { value: 0 },
      uPixelRatio: { value: this.pixelRatio },
      uOpacity: { value: this.reducedMotion ? 0.32 : 0.42 },
    };
    const brainMat = new THREE.ShaderMaterial({
      vertexShader: BRAIN_VERT,
      fragmentShader: BRAIN_FRAG,
      uniforms: this.brainUniforms,
      transparent: true,
      depthWrite: false,
      blending: THREE.AdditiveBlending,
    });
    this.brainPoints = new THREE.Points(cloudGeo, brainMat);
    this.brainPoints.frustumCulled = false;
    this.brainPoints.renderOrder = 0;
    this.scene.add(this.brainPoints);

    REGIONS.forEach((r) => this.regionColors.set(r, new THREE.Color(REGION_COLOR[r])));

    // Deep-space dust field behind and around the brain.
    const stars = buildStarfield();
    const starGeo = new THREE.BufferGeometry();
    starGeo.setAttribute('position', new THREE.BufferAttribute(stars.positions, 3));
    starGeo.setAttribute('aColor', new THREE.BufferAttribute(stars.colors, 3));
    starGeo.setAttribute('aSize', new THREE.BufferAttribute(stars.sizes, 1));
    starGeo.setAttribute('aSeed', new THREE.BufferAttribute(stars.seeds, 1));
    this.starUniforms = {
      uTime: { value: 0 },
      uPixelRatio: { value: this.pixelRatio },
      uOpacity: { value: this.reducedMotion ? 0.32 : 0.58 },
    };
    const starMat = new THREE.ShaderMaterial({
      vertexShader: BRAIN_VERT,
      fragmentShader: BRAIN_FRAG,
      uniforms: this.starUniforms,
      transparent: true,
      depthWrite: false,
      blending: THREE.AdditiveBlending,
    });
    this.starPoints = new THREE.Points(starGeo, starMat);
    this.starPoints.frustumCulled = false;
    this.starPoints.renderOrder = -2;
    this.scene.add(this.starPoints);

    // Faint synaptic web inside the silhouette.
    const web = buildBrainWeb(cloud);
    if (web) {
      const webGeo = new THREE.BufferGeometry();
      webGeo.setAttribute('position', new THREE.BufferAttribute(web.positions, 3));
      webGeo.setAttribute('color', new THREE.BufferAttribute(web.colors, 3));
      const webMat = new THREE.LineBasicMaterial({
        vertexColors: true,
        transparent: true,
        opacity: 0.16,
        blending: THREE.AdditiveBlending,
        depthWrite: false,
        toneMapped: false,
      });
      this.brainWeb = new THREE.LineSegments(webGeo, webMat);
      this.brainWeb.frustumCulled = false;
      this.brainWeb.renderOrder = -1;
      this.scene.add(this.brainWeb);
    }

    // Soft nebula sprites behind the brain volume.
    this.glowTexture = makeGlowTexture();
    const makeGlow = (color: number, opacity: number, x: number, y: number, z: number, scale: number) => {
      const mat = new THREE.SpriteMaterial({
        map: this.glowTexture,
        color,
        transparent: true,
        opacity,
        blending: THREE.AdditiveBlending,
        depthWrite: false,
        depthTest: false,
        toneMapped: false,
      });
      const sprite = new THREE.Sprite(mat);
      sprite.position.set(x, y, z);
      sprite.scale.setScalar(scale);
      sprite.renderOrder = -3;
      sprite.userData.baseOpacity = opacity;
      this.scene.add(sprite);
      this.glowSprites.push(sprite);
    };
    makeGlow(0x6d5cff, 0.3, -0.05, 0.12, -1.1, 4.6);
    makeGlow(0x22d3ee, 0.14, 0.85, -0.3, -1.4, 2.8);

    // Two tilted orbital energy rings that slowly breathe around the brain.
    const ringSpecs: Array<{ radius: number; tube: number; color: number; opacity: number; rot: [number, number, number]; speed: number }> = [
      { radius: 1.12, tube: 0.003, color: 0x7c8cff, opacity: 0.16, rot: [1.14, 0.16, 0.28], speed: 0.22 },
      { radius: 1.32, tube: 0.002, color: 0x22d3ee, opacity: 0.09, rot: [-0.96, -0.32, -0.42], speed: -0.15 },
    ];
    ringSpecs.forEach((spec, idx) => {
      const mat = new THREE.MeshBasicMaterial({
        color: spec.color,
        transparent: true,
        opacity: spec.opacity,
        blending: THREE.AdditiveBlending,
        depthWrite: false,
        toneMapped: false,
      });
      const ring = new THREE.Mesh(new THREE.TorusGeometry(spec.radius, spec.tube, 8, 160), mat);
      ring.position.set(0, 0.02, -0.04);
      ring.rotation.set(spec.rot[0], spec.rot[1], spec.rot[2]);
      ring.userData.baseRot = spec.rot;
      ring.userData.phase = idx * 1.7;
      ring.userData.speed = spec.speed;
      ring.renderOrder = 1;
      this.scene.add(ring);
      this.orbitRings.push(ring);
    });

    // Post-processing: bloom + output.
    this.composer = new EffectComposer(this.renderer);
    this.composer.setPixelRatio(this.pixelRatio);
    this.composer.addPass(new RenderPass(this.scene, this.camera));
    this.bloomPass = new UnrealBloomPass(new THREE.Vector2(1, 1), 0.5, 0.42, 0.3);
    this.composer.addPass(this.bloomPass);
    this.composer.addPass(new OutputPass());

    // Events
    const dom = this.renderer.domElement;
    dom.addEventListener('pointermove', this.onPointerMove);
    dom.addEventListener('pointerdown', this.onPointerDown);
    dom.addEventListener('pointerleave', this.onPointerLeave);
    dom.addEventListener('dblclick', this.onDoubleClick);
    window.addEventListener('pointerup', this.onPointerUp);
    window.addEventListener('pointercancel', this.onPointerUp);
    this.controls.addEventListener('start', this.onControlsStart);
    this.controls.addEventListener('change', this.wake);

    this.resizeObs = new ResizeObserver(() => this.resize());
    this.resizeObs.observe(container);
    this.timer.connect(document);
    this.resize();
    this.raf = requestAnimationFrame(this.frame);
  }

  // -------------------------------------------------------------- public API

  setGraph(nodes: GraphNode[], edges: GraphEdge[]): void {
    if (this.disposed) return;
    this.nodes = nodes;
    this.edges = edges;
    this.nodeIndex = new Map(nodes.map((n, i) => [n.id, i]));
    this.largestModule = Math.max(1, ...nodes.map((n) => n.fileCount ?? 1));
    this.hoveredId = null;
    this.hoverFromUi = false;
    this.lensIds = null;
    this.wake();
    this.tooltip.style.display = 'none';
    this.disposeGraphObjects();

    if (nodes.length > 0) {
      // Neuron cores (instanced, raycastable).
      this.neuronGeo = new THREE.IcosahedronGeometry(1, 2);
      this.neuronMat = new THREE.MeshBasicMaterial({ toneMapped: false });
      const neurons = new THREE.InstancedMesh(this.neuronGeo, this.neuronMat, nodes.length);
      neurons.count = nodes.length;
      neurons.frustumCulled = false;
      neurons.renderOrder = 3;
      this.scene.add(neurons);
      this.neurons = neurons;

      // Glow halos (point sprites, additive).
      const n = nodes.length;
      const pos = new Float32Array(n * 3);
      const col = new Float32Array(n * 3);
      const size = new Float32Array(n);
      const alpha = new Float32Array(n);
      const seed = new Float32Array(n);
      nodes.forEach((node, i) => {
        pos[i * 3] = node.pos[0];
        pos[i * 3 + 1] = node.pos[1];
        pos[i * 3 + 2] = node.pos[2];
        col[i * 3] = 1;
        col[i * 3 + 1] = 1;
        col[i * 3 + 2] = 1;
        seed[i] = (i * 0.6180339887) % 1;
      });
      this.haloGeo = new THREE.BufferGeometry();
      this.haloGeo.setAttribute('position', new THREE.BufferAttribute(pos, 3));
      this.haloColorAttr = new THREE.BufferAttribute(col, 3);
      this.haloSizeAttr = new THREE.BufferAttribute(size, 1);
      this.haloAlphaAttr = new THREE.BufferAttribute(alpha, 1);
      this.haloGeo.setAttribute('aColor', this.haloColorAttr);
      this.haloGeo.setAttribute('aSize', this.haloSizeAttr);
      this.haloGeo.setAttribute('aAlpha', this.haloAlphaAttr);
      this.haloGeo.setAttribute('aSeed', new THREE.BufferAttribute(seed, 1));
      this.haloUniforms = {
        uTime: { value: 0 },
        uPixelRatio: { value: this.pixelRatio },
      };
      this.haloMat = new THREE.ShaderMaterial({
        vertexShader: HALO_VERT,
        fragmentShader: HALO_FRAG,
        uniforms: this.haloUniforms,
        transparent: true,
        depthWrite: false,
        blending: THREE.AdditiveBlending,
      });
      const halos = new THREE.Points(this.haloGeo, this.haloMat);
      halos.frustumCulled = false;
      halos.renderOrder = 4;
      this.scene.add(halos);
      this.haloPoints = halos;

      // Selection ring.
      this.ringMat = new THREE.MeshBasicMaterial({
        color: 0xffffff,
        transparent: true,
        opacity: 0.85,
        blending: THREE.AdditiveBlending,
        depthWrite: false,
        depthTest: false,
        toneMapped: false,
      });
      this.ring = new THREE.Mesh(new THREE.TorusGeometry(1, 0.06, 8, 56), this.ringMat);
      this.ring.renderOrder = 6;
      this.ring.visible = false;
      this.scene.add(this.ring);
    }

    this.rebuildNodeLabels();
    this.applyStyle();
  }

  setLensEdges(edges: GraphEdge[]): void {
    this.lensEdges = edges;
    if (this.updateLens()) this.applyNodes();
  }

  /** Highlight a node from outside the canvas (label or navigator row). */
  setUiHover(id: string | null): void {
    if (this.disposed) return;
    this.hoverFromUi = id !== null;
    this.setHovered(id !== null && this.nodeIndex.has(id) ? id : null);
  }

  setSelected(id: string | null): void {
    if (this.selectedId === id) return;
    this.selectedId = id;
    this.refreshSafeBounds();
    this.wake();
    // Selection affects node cores/halos, ring and chip; line geometry/colors
    // deliberately do not depend on selection so clicking never rebuilds 16k
    // line segments on a large code graph.
    this.applyStyle(false);
  }

  setHiddenRegions(regions: Set<Region>): void {
    this.hiddenRegions = new Set(regions);
    this.wake();
    this.applyStyle();
  }

  setHighlight(ids: Set<string> | null): void {
    const next = ids && ids.size > 0 ? ids : null;
    const prev = this.highlightIds;
    if (
      (!prev && !next) ||
      (prev &&
        next &&
        prev.size === next.size &&
        [...next].every((id) => prev.has(id)))
    ) {
      return;
    }
    this.highlightIds = next;
    this.wake();
    this.highlightHasCode = false;
    if (this.highlightIds) {
      for (const id of this.highlightIds) {
        if (id.startsWith('code:') || id.startsWith('module:')) {
          this.highlightHasCode = true;
          break;
        }
      }
    }
    this.applyStyle();
  }

  setShowSemantic(show: boolean): void {
    this.wake();
    this.showSemantic = show;
    if (this.semanticLines) this.semanticLines.visible = show;
  }

  setShowLabels(show: boolean): void {
    this.wake();
    this.showLabels = show;
  }

  setAutoRotate(enabled: boolean): void {
    this.autoRotate = enabled;
    this.controls.autoRotate = enabled && !this.tween;
  }

  setLabels(labels: SceneLabels): void {
    this.labels = labels;
    for (const region of REGIONS) {
      const el = this.regionEls.get(region);
      if (el?.lastElementChild) el.lastElementChild.textContent = labels.regionNames[region];
    }
    for (const label of this.nodeLabels) {
      const node = this.nodes[this.nodeIndex.get(label.id) ?? -1];
      if (!node) continue;
      this.fillNodeLabel(label, node);
    }
    this.refreshSelectedChip();
    this.refreshTooltip();
  }

  focusSelected(): void {
    if (this.selectedId) this.focusNode(this.selectedId);
  }

  resetView(): void {
    if (this.disposed) return;
    this.startTween(HOME_POS, HOME_TARGET, this.reducedMotion ? 1 : 850);
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    cancelAnimationFrame(this.raf);
    this.timer.dispose();
    this.resizeObs.disconnect();
    const dom = this.renderer.domElement;
    dom.removeEventListener('pointermove', this.onPointerMove);
    dom.removeEventListener('pointerdown', this.onPointerDown);
    dom.removeEventListener('pointerleave', this.onPointerLeave);
    dom.removeEventListener('dblclick', this.onDoubleClick);
    window.removeEventListener('pointerup', this.onPointerUp);
    window.removeEventListener('pointercancel', this.onPointerUp);
    this.controls.removeEventListener('start', this.onControlsStart);
    this.controls.removeEventListener('change', this.wake);
    this.controls.dispose();
    this.disposeGraphObjects();
    // Brain cloud + atmosphere
    this.scene.remove(this.brainPoints);
    this.brainPoints.geometry.dispose();
    (this.brainPoints.material as THREE.Material).dispose();
    this.scene.remove(this.starPoints);
    this.starPoints.geometry.dispose();
    (this.starPoints.material as THREE.Material).dispose();
    if (this.brainWeb) {
      this.scene.remove(this.brainWeb);
      this.brainWeb.geometry.dispose();
      (this.brainWeb.material as THREE.Material).dispose();
      this.brainWeb = null;
    }
    for (const ring of this.orbitRings) {
      this.scene.remove(ring);
      ring.geometry.dispose();
      (ring.material as THREE.Material).dispose();
    }
    this.orbitRings = [];
    for (const sprite of this.glowSprites) {
      this.scene.remove(sprite);
      (sprite.material as THREE.SpriteMaterial).dispose();
    }
    this.glowSprites = [];
    this.glowTexture?.dispose();
    this.glowTexture = null;
    this.bloomPass.dispose();
    this.composer.dispose();
    this.renderer.dispose();
    try {
      this.renderer.forceContextLoss();
    } catch {
      /* already lost */
    }
    dom.remove();
    this.overlay.remove();
  }

  // -------------------------------------------------------------- internals

  private clearNodeLabels(): void {
    for (const label of this.nodeLabels) label.el.remove();
    this.nodeLabels = [];
  }

  private fillNodeLabel(label: NodeLabel, node: GraphNode): void {
    label.nameEl.textContent = node.shortName ?? node.title;
    const parts = [node.title];
    if (node.layer === 'module') {
      const files = this.labels?.fileCount(node.fileCount ?? 0) ?? `${node.fileCount ?? 0} files`;
      if (label.metaEl) label.metaEl.textContent = files;
      parts.push(files);
    }
    const memories = node.memoryCount ?? 0;
    if (label.badgeEl) label.badgeEl.textContent = String(memories);
    if (memories > 0 && this.labels) parts.push(this.labels.memoryCount(memories));
    label.el.title = parts.join(' — ');
    label.el.setAttribute('aria-label', parts.join(', '));
  }

  private rebuildNodeLabels(): void {
    this.clearNodeLabels();
    // A label is only ever placed for the most important files, so a folder
    // with hundreds of them does not need hundreds of DOM buttons.
    let candidates = this.nodes.filter((n) => n.shortName !== undefined);
    if (candidates.length > MAX_LABEL_ELEMENTS) {
      candidates = [...candidates]
        .sort((a, b) => b.importance - a.importance || a.title.localeCompare(b.title))
        .slice(0, MAX_LABEL_ELEMENTS);
    }
    for (const node of candidates) {
      const kind = node.layer ?? 'memory';
      const el = document.createElement('button');
      el.type = 'button';
      el.className = `brain-node-label brain-node-label-${kind}`;
      el.dataset.nodeId = node.id;
      const dot = document.createElement('span');
      dot.className = 'brain-node-label-dot';
      dot.style.background = node.color ?? REGION_COLOR[node.region];
      const nameEl = document.createElement('span');
      nameEl.className = 'brain-node-label-name';
      el.append(dot, nameEl);
      let metaEl: HTMLSpanElement | null = null;
      if (kind === 'module') {
        metaEl = document.createElement('span');
        metaEl.className = 'brain-node-label-meta';
        el.append(metaEl);
      }
      let badgeEl: HTMLSpanElement | null = null;
      if ((node.memoryCount ?? 0) > 0) {
        badgeEl = document.createElement('span');
        badgeEl.className = 'brain-memory-badge';
        el.append(badgeEl);
      }
      const label: NodeLabel = { id: node.id, el, nameEl, metaEl, badgeEl };
      this.fillNodeLabel(label, node);
      el.addEventListener('click', (event) => {
        event.stopPropagation();
        this.cb.onSelect(node.id);
      });
      el.addEventListener('pointerenter', () => this.setUiHover(node.id));
      el.addEventListener('pointerleave', () => this.setUiHover(null));
      el.addEventListener('focus', () => this.setUiHover(node.id));
      el.addEventListener('blur', () => this.setUiHover(null));
      // Zooming must keep working while the cursor is over a label.
      el.addEventListener(
        'wheel',
        (event) => {
          event.preventDefault();
          this.renderer.domElement.dispatchEvent(new WheelEvent('wheel', event));
        },
        { passive: false },
      );
      el.style.display = 'none';
      this.labelLayer.appendChild(el);
      this.nodeLabels.push(label);
    }
  }

  private disposeGraphObjects(): void {
    this.clearNodeLabels();
    this.disposeLens();
    if (this.codeLines) {
      this.scene.remove(this.codeLines);
      this.codeLines.geometry.dispose();
      (this.codeLines.material as THREE.Material).dispose();
      this.codeLines = null;
    }
    if (this.neurons) {
      this.scene.remove(this.neurons);
      this.neurons.dispose();
      this.neurons = null;
    }
    this.neuronGeo?.dispose();
    this.neuronGeo = null;
    this.neuronMat?.dispose();
    this.neuronMat = null;
    if (this.haloPoints) {
      this.scene.remove(this.haloPoints);
      this.haloPoints = null;
    }
    this.haloGeo?.dispose();
    this.haloGeo = null;
    this.haloMat?.dispose();
    this.haloMat = null;
    this.haloUniforms = null;
    this.haloSizeAttr = null;
    this.haloAlphaAttr = null;
    this.haloColorAttr = null;
    if (this.explicitLines) {
      this.scene.remove(this.explicitLines);
      this.explicitLines.geometry.dispose();
      (this.explicitLines.material as THREE.Material).dispose();
      this.explicitLines = null;
    }
    if (this.semanticLines) {
      this.scene.remove(this.semanticLines);
      this.semanticLines.geometry.dispose();
      (this.semanticLines.material as THREE.Material).dispose();
      this.semanticLines = null;
    }
    if (this.pulsePoints) {
      this.scene.remove(this.pulsePoints);
      this.pulsePoints.geometry.dispose();
      (this.pulsePoints.material as THREE.Material).dispose();
      this.pulsePoints = null;
    }
    this.pulseUniforms = null;
    if (this.ring) {
      this.scene.remove(this.ring);
      this.ring.geometry.dispose();
      this.ringMat?.dispose();
      this.ring = null;
      this.ringMat = null;
    }
  }

  private isHidden(node: GraphNode): boolean {
    // Indexed code files/modules are filtered by the layer/language controls in
    // BrainMap; the anatomical region toggles only hide memory nodes.
    if (node.layer === 'code' || node.layer === 'module') return false;
    return this.hiddenRegions.has(node.region);
  }

  private nodeColor(node: GraphNode): THREE.Color {
    if (node.color) return this.tmpNodeColor.set(node.color);
    return this.regionColors.get(node.region) ?? this.fallbackColor;
  }

  private isLit(node: GraphNode): boolean {
    if (this.lensIds) return this.lensIds.has(node.id) || node.id === this.selectedId;
    const hl = this.highlightIds;
    if (!hl) return true;
    // Memory search results do not mention code files: keep the code layer
    // fully lit instead of dimming every file when no file is highlighted.
    if ((node.layer === 'code' || node.layer === 'module') && !this.highlightHasCode) return true;
    return hl.has(node.id) || node.id === this.selectedId;
  }

  /** Folder size relative to the largest one on screen, so big folders stand
   *  out in a 10-file project and in a 2,000-file one. */
  private moduleShare(node: GraphNode): number {
    return Math.sqrt((node.fileCount ?? 1) / this.largestModule);
  }

  private nodeRadius(node: GraphNode): number {
    if (node.layer === 'module') {
      return 0.016 + 0.026 * this.moduleShare(node);
    }
    if (node.layer === 'code') {
      return 0.013 + 0.007 * clamp(node.importance, 0, 1);
    }
    return 0.007 + 0.0105 * Math.sqrt(clamp(node.importance, 0, 1)) + 0.001 * Math.min(node.degree, 10);
  }

  private haloBaseSize(node: GraphNode): number {
    if (node.layer === 'module') {
      return 11 + 13 * this.moduleShare(node);
    }
    if (node.layer === 'code') {
      return 10 + clamp(node.importance, 0, 1) * 8;
    }
    return 14 + clamp(node.importance, 0, 1) * 15 + Math.min(node.degree, 10) * 0.75;
  }

  private applyNodes(): void {
    const nodes = this.nodes;
    this.visibleFlags = nodes.map((node) => !this.isHidden(node));
    if (!this.neurons || !this.haloSizeAttr || !this.haloAlphaAttr || !this.haloColorAttr) return;

    for (let i = 0; i < nodes.length; i++) {
      const node = nodes[i];
      const hidden = !this.visibleFlags[i];
      const lit = this.isLit(node);
      const selected = node.id === this.selectedId;
      const hovered = node.id === this.hoveredId;
      const isIndexed = node.layer === 'code' || node.layer === 'module';
      const regionColor = this.nodeColor(node);

      // Neuron core
      let scale = this.nodeRadius(node);
      if (hidden) scale = 0;
      else {
        if (!lit) scale *= 0.72;
        if (selected) scale *= 1.32;
        if (hovered) scale *= 1.16;
      }
      this.dummy.position.set(node.pos[0], node.pos[1], node.pos[2]);
      this.dummy.scale.setScalar(scale);
      this.dummy.rotation.set(0, 0, 0);
      this.dummy.updateMatrix();
      this.neurons.setMatrixAt(i, this.dummy.matrix);

      this.tmpColor.copy(regionColor);
      if (!lit) this.tmpColor.multiplyScalar(0.22);
      else this.tmpColor.multiplyScalar(0.86 + 0.22 * node.importance);
      if (selected) this.tmpColor.lerp(this.whiteColor, 0.24);
      this.neurons.setColorAt(i, this.tmpColor);

      // Halo — code/module neurons use a softer halo so they feel at home in
      // the brain cloud without outshining memory nodes.
      let hSize = this.haloBaseSize(node);
      let hAlpha = isIndexed ? 0.32 + 0.2 * node.importance : 0.44 + 0.26 * node.importance;
      if (hidden) {
        hSize = 0;
        hAlpha = 0;
      } else {
        if (!lit) {
          hSize *= 0.55;
          hAlpha *= 0.22;
        }
        if (selected) {
          hSize *= 1.55;
          hAlpha = isIndexed ? 0.78 : 0.96;
        } else if (hovered) {
          hSize *= 1.25;
          hAlpha = isIndexed ? 0.68 : 0.82;
        }
      }
      this.haloSizeAttr.setX(i, hSize);
      this.haloAlphaAttr.setX(i, hAlpha);
      this.tmpColor.copy(regionColor);
      if (!lit) this.tmpColor.multiplyScalar(0.35);
      else if (selected) this.tmpColor.lerp(this.whiteColor, 0.25);
      this.haloColorAttr.setXYZ(i, this.tmpColor.r, this.tmpColor.g, this.tmpColor.b);
    }
    this.neurons.instanceMatrix.needsUpdate = true;
    if (this.neurons.instanceColor) this.neurons.instanceColor.needsUpdate = true;
    this.haloSizeAttr.needsUpdate = true;
    this.haloAlphaAttr.needsUpdate = true;
    this.haloColorAttr.needsUpdate = true;
  }

  private applyStyle(rebuildLines = true): void {
    if (this.disposed) return;
    this.applyNodes();
    if (rebuildLines) this.updateLines();
    this.refreshSelectedChip();
    this.refreshTooltip();
  }

  /** Append one code link as a curve that brightens from its source towards its
   *  target, so direction stays readable without arrowheads. */
  private pushCodeCurve(edge: GraphEdge, a: GraphNode, b: GraphNode, pos: number[], col: number[]): void {
    const [ax, ay, az] = a.pos;
    const [bx, by, bz] = b.pos;
    const wobble = Math.sin(edge.id * 1.618 + 0.7);
    const cx = (ax + bx) * 0.42 + 0.05 * wobble;
    const cy = (ay + by) * 0.42 + 0.06 * Math.cos(edge.id * 0.77);
    const cz = (az + bz) * 0.42 + 0.05 * wobble;
    const base = new THREE.Color(edge.flow ? FLOW_COLOR[edge.flow] : relationColor(edge.relation));
    base.multiplyScalar(0.5 + 0.5 * clamp(edge.weight, 0, 1));
    const SEGMENTS = 8;
    const at = (t: number): [number, number, number] => {
      const u = 1 - t;
      return [
        u * u * ax + 2 * u * t * cx + t * t * bx,
        u * u * ay + 2 * u * t * cy + t * t * by,
        u * u * az + 2 * u * t * cz + t * t * bz,
      ];
    };
    let prev = at(0);
    let prevShade = 0.3;
    for (let s = 1; s <= SEGMENTS; s++) {
      const t = s / SEGMENTS;
      const next = at(t);
      const shade = 0.3 + 0.8 * t;
      pos.push(...prev, ...next);
      col.push(base.r * prevShade, base.g * prevShade, base.b * prevShade);
      col.push(base.r * shade, base.g * shade, base.b * shade);
      prev = next;
      prevShade = shade;
    }
  }

  private buildCodeLines(pos: number[], col: number[]): THREE.LineSegments {
    const geo = new THREE.BufferGeometry();
    geo.setAttribute('position', new THREE.BufferAttribute(new Float32Array(pos), 3));
    geo.setAttribute('color', new THREE.BufferAttribute(new Float32Array(col), 3));
    const mat = new THREE.LineBasicMaterial({
      vertexColors: true,
      transparent: true,
      opacity: 0.92,
      blending: THREE.NormalBlending,
      depthWrite: false,
      toneMapped: false,
    });
    const lines = new THREE.LineSegments(geo, mat);
    lines.frustumCulled = false;
    lines.renderOrder = 2;
    this.scene.add(lines);
    return lines;
  }

  private disposeLens(): void {
    if (!this.lensLines) return;
    this.scene.remove(this.lensLines);
    this.lensLines.geometry.dispose();
    (this.lensLines.material as THREE.Material).dispose();
    this.lensLines = null;
  }

  /** Draw the links of the hovered node and fade the rest. Returns true when the
   *  node styling has to be refreshed. */
  private updateLens(): boolean {
    const hadLens = this.lensIds !== null;
    this.disposeLens();
    this.lensIds = null;
    const id = this.hoveredId;
    const node = id ? this.nodes[this.nodeIndex.get(id) ?? -1] : undefined;
    if (id && node && this.lensEdges.length > 0) {
      const pos: number[] = [];
      const col: number[] = [];
      const ids = new Set<string>([id]);
      for (const edge of this.lensEdges) {
        if (edge.source !== id && edge.target !== id) continue;
        const a = this.nodes[this.nodeIndex.get(edge.source) ?? -1];
        const b = this.nodes[this.nodeIndex.get(edge.target) ?? -1];
        if (!a || !b || this.isHidden(a) || this.isHidden(b)) continue;
        const flow = edge.layer === 'code' ? (edge.source === id ? 'out' : 'in') : undefined;
        this.pushCodeCurve({ ...edge, flow }, a, b, pos, col);
        ids.add(a.id);
        ids.add(b.id);
      }
      if (pos.length > 0) {
        this.lensLines = this.buildCodeLines(pos, col);
        // Hovering a memory only reveals its file link; it never fades the brain.
        if (node.layer === 'module' || node.layer === 'code') this.lensIds = ids;
      }
    }
    const faded = this.lensIds !== null;
    if (this.codeLines) (this.codeLines.material as THREE.LineBasicMaterial).opacity = faded ? 0.14 : 0.92;
    if (this.pulsePoints) this.pulsePoints.visible = !faded;
    if (this.explicitLines) {
      const mat = this.explicitLines.material as THREE.LineBasicMaterial;
      mat.userData.fullOpacity ??= mat.opacity;
      mat.opacity = (mat.userData.fullOpacity as number) * (faded ? 0.25 : 1);
    }
    return hadLens || faded;
  }

  private setHovered(id: string | null): void {
    if (id === this.hoveredId) return;
    this.hoveredId = id;
    this.wake();
    this.updateLens();
    this.applyNodes();
    this.refreshTooltip();
  }

  /** Return to full frame rate for a moment. */
  private wake = (): void => {
    this.lastActive = performance.now();
  };

  /** Minimum time between frames. A still map does not need 60 fps, and the
   *  window often sits next to a terminal while the user works there. */
  private frameGap(nowMs: number): number {
    if (this.tween || this.dragging || nowMs - this.lastActive < ACTIVE_MS) return 0;
    const focused = document.hasFocus();
    // The slow turn looks the same at 30 fps for half the work.
    if (this.autoRotate) return focused ? 33 : 66;
    if (!focused) return 125;
    return this.pulsePoints ? 33 : 66;
  }

  private updateLines(): void {
    // Dispose previous line objects.
    if (this.explicitLines) {
      this.scene.remove(this.explicitLines);
      this.explicitLines.geometry.dispose();
      (this.explicitLines.material as THREE.Material).dispose();
      this.explicitLines = null;
    }
    if (this.codeLines) {
      this.scene.remove(this.codeLines);
      this.codeLines.geometry.dispose();
      (this.codeLines.material as THREE.Material).dispose();
      this.codeLines = null;
    }
    if (this.semanticLines) {
      this.scene.remove(this.semanticLines);
      this.semanticLines.geometry.dispose();
      (this.semanticLines.material as THREE.Material).dispose();
      this.semanticLines = null;
    }
    if (this.pulsePoints) {
      this.scene.remove(this.pulsePoints);
      this.pulsePoints.geometry.dispose();
      (this.pulsePoints.material as THREE.Material).dispose();
      this.pulsePoints = null;
    }
    this.pulseUniforms = null;
    if (this.nodes.length === 0) return;

    const explicitPos: number[] = [];
    const explicitCol: number[] = [];
    const codePos: number[] = [];
    const codeCol: number[] = [];
    const semPos: number[] = [];
    const semCol: number[] = [];
    const pulsePos: number[] = [];
    const pulseControl: number[] = [];
    const pulseEnd: number[] = [];
    const pulseColor: number[] = [];
    const pulsePhase: number[] = [];
    const pulseSpeed: number[] = [];
    const pulseSize: number[] = [];
    const MAX_PULSES = 720;
    const baseColor = new THREE.Color();
    const semBase = new THREE.Color(relationColor('similar_to'));
    const hl = this.highlightIds;

    for (const edge of this.edges) {
      const ai = this.nodeIndex.get(edge.source);
      const bi = this.nodeIndex.get(edge.target);
      if (ai === undefined || bi === undefined) continue;
      const a = this.nodes[ai];
      const b = this.nodes[bi];
      if (this.isHidden(a) || this.isHidden(b)) continue;

      const ax = a.pos[0];
      const ay = a.pos[1];
      const az = a.pos[2];
      const bx = b.pos[0];
      const by = b.pos[1];
      const bz = b.pos[2];
      const mx = (ax + bx) * 0.5;
      const my = (ay + by) * 0.5;
      const mz = (az + bz) * 0.5;
      const wobble = Math.sin(edge.id * 1.618 + 0.7);
      const cx = mx * 0.84 + 0.05 * wobble;
      const cy = my * 0.84 + 0.06 * Math.cos(edge.id * 0.77);
      const cz = mz * 0.84 + 0.05 * wobble;

      // Code links are an opt-in lens, drawn as crisp solid lines with normal
      // blending and no pulses so 746 links cannot bloom into a white cloud.
      if (edge.layer === 'code') {
        this.pushCodeCurve(edge, a, b, codePos, codeCol);
        continue;
      }

      const bothHighlighted = Boolean(hl && hl.has(a.id) && hl.has(b.id));
      const litEdge = !hl || bothHighlighted;
      const dim = !litEdge;

      if (edge.semantic) {
        baseColor.copy(semBase);
        let factor = dim ? 0.16 : 0.5;
        if (bothHighlighted) factor = 0.95;
        baseColor.multiplyScalar(factor);
        semPos.push(ax, ay, az, bx, by, bz);
        for (let k = 0; k < 2; k++) semCol.push(baseColor.r, baseColor.g, baseColor.b);
        continue;
      }

      baseColor.set(relationColor(edge.relation));
      let factor = dim ? 0.22 : 0.82 + 0.25 * clamp(edge.weight, 0, 1);
      if (bothHighlighted) factor = 1.2;
      baseColor.multiplyScalar(factor);

      if (pulsePos.length / 3 < MAX_PULSES) {
        pulsePos.push(ax, ay, az);
        pulseControl.push(cx, cy, cz);
        pulseEnd.push(bx, by, bz);
        const pc = baseColor.clone().lerp(this.whiteColor, 0.06);
        pulseColor.push(pc.r, pc.g, pc.b);
        pulsePhase.push(((edge.id * 0.6180339887) % 1 + 1) % 1);
        pulseSpeed.push(0.09 + 0.13 * clamp(edge.weight, 0, 1) + 0.04 * ((edge.id * 0.37) % 1));
        pulseSize.push(8 + 5 * clamp(edge.weight, 0, 1));
      }
      let px = ax;
      let py = ay;
      let pz = az;
      for (let s = 1; s <= 10; s++) {
        const t = s / 10;
        const u = 1 - t;
        const qx = u * u * ax + 2 * u * t * cx + t * t * bx;
        const qy = u * u * ay + 2 * u * t * cy + t * t * by;
        const qz = u * u * az + 2 * u * t * cz + t * t * bz;
        explicitPos.push(px, py, pz, qx, qy, qz);
        const arc = Math.sin(Math.PI * t);
        const col = this.tmpColor.copy(baseColor).lerp(this.whiteColor, 0.04 + 0.12 * arc).multiplyScalar(0.74 + 0.3 * arc);
        explicitCol.push(col.r, col.g, col.b, col.r, col.g, col.b);
        px = qx;
        py = qy;
        pz = qz;
      }
    }

    if (explicitPos.length > 0) {
      const geo = new THREE.BufferGeometry();
      geo.setAttribute('position', new THREE.BufferAttribute(new Float32Array(explicitPos), 3));
      geo.setAttribute('color', new THREE.BufferAttribute(new Float32Array(explicitCol), 3));
      const mat = new THREE.LineBasicMaterial({
        vertexColors: true,
        transparent: true,
        opacity: 0.68,
        blending: THREE.AdditiveBlending,
        depthWrite: false,
        toneMapped: false,
      });
      this.explicitLines = new THREE.LineSegments(geo, mat);
      this.explicitLines.frustumCulled = false;
      this.explicitLines.renderOrder = 2;
      this.scene.add(this.explicitLines);
    }

    if (codePos.length > 0) this.codeLines = this.buildCodeLines(codePos, codeCol);

    if (pulsePos.length > 0) {
      const geo = new THREE.BufferGeometry();
      geo.setAttribute('position', new THREE.BufferAttribute(new Float32Array(pulsePos), 3));
      geo.setAttribute('aControl', new THREE.BufferAttribute(new Float32Array(pulseControl), 3));
      geo.setAttribute('aEnd', new THREE.BufferAttribute(new Float32Array(pulseEnd), 3));
      geo.setAttribute('aColor', new THREE.BufferAttribute(new Float32Array(pulseColor), 3));
      geo.setAttribute('aPhase', new THREE.BufferAttribute(new Float32Array(pulsePhase), 1));
      geo.setAttribute('aSpeed', new THREE.BufferAttribute(new Float32Array(pulseSpeed), 1));
      geo.setAttribute('aSize', new THREE.BufferAttribute(new Float32Array(pulseSize), 1));
      this.pulseUniforms = {
        uTime: { value: this.elapsed },
        uPixelRatio: { value: this.pixelRatio },
      };
      const mat = new THREE.ShaderMaterial({
        vertexShader: PULSE_VERT,
        fragmentShader: PULSE_FRAG,
        uniforms: this.pulseUniforms,
        transparent: true,
        depthWrite: false,
        blending: THREE.AdditiveBlending,
      });
      this.pulsePoints = new THREE.Points(geo, mat);
      this.pulsePoints.frustumCulled = false;
      this.pulsePoints.renderOrder = 3;
      this.scene.add(this.pulsePoints);
    }

    if (semPos.length > 0) {
      const geo = new THREE.BufferGeometry();
      geo.setAttribute('position', new THREE.BufferAttribute(new Float32Array(semPos), 3));
      geo.setAttribute('color', new THREE.BufferAttribute(new Float32Array(semCol), 3));
      const mat = new THREE.LineBasicMaterial({
        vertexColors: true,
        transparent: true,
        opacity: 0.42,
        blending: THREE.AdditiveBlending,
        depthWrite: false,
        toneMapped: false,
      });
      this.semanticLines = new THREE.LineSegments(geo, mat);
      this.semanticLines.frustumCulled = false;
      this.semanticLines.renderOrder = 1;
      this.semanticLines.visible = this.showSemantic;
      this.scene.add(this.semanticLines);
    }
    this.updateLens();
  }

  private refreshSelectedChip(): void {
    const node = this.selectedId ? this.nodes[this.nodeIndex.get(this.selectedId) ?? -1] : undefined;
    if (!node || !this.labels) {
      this.selectedChip.style.display = 'none';
      return;
    }
    this.selectedChip.style.display = 'flex';
    const color = node.color ?? REGION_COLOR[node.region];
    this.selectedChipDot.style.background = color;
    this.selectedChipDot.style.boxShadow = `0 0 10px ${color}`;
    this.selectedChipText.textContent = node.title;
    this.chipSize = [0, 0];
  }

  private refreshTooltip(): void {
    const node = this.hoveredId ? this.nodes[this.nodeIndex.get(this.hoveredId) ?? -1] : undefined;
    if (!node || !this.labels) {
      this.tooltip.style.display = 'none';
      return;
    }
    const labels = this.labels;
    const color = node.color ?? REGION_COLOR[node.region];
    this.tooltipDot.style.background = color;
    this.tooltipDot.style.boxShadow = `0 0 9px ${color}`;
    this.tooltipMeta.textContent =
      node.layer === 'code'
        ? labels.codeMeta(node.lang ?? 'file', node.lines ?? 0, node.symbols ?? 0)
        : node.layer === 'module'
          ? [
              labels.fileCount(node.fileCount ?? 0),
              ...(node.memoryCount ? [labels.memoryCount(node.memoryCount)] : []),
            ].join(' · ')
          : `${labels.kindName(node.kind)} · ${Math.round(node.confidence * 100)}%`;
    this.tooltipTitle.textContent = node.title;
    this.tooltipStatus.textContent = labels.statusName(node.status);
    this.tooltipStatus.style.color = TONE_COLOR[statusTone(node.status)] ?? '#8b94b0';
    this.tooltipStatus.style.borderColor = `${TONE_COLOR[statusTone(node.status)] ?? '#8b94b0'}55`;
  }

  private startTween(toPos: THREE.Vector3, toTarget: THREE.Vector3, dur: number): void {
    this.wake();
    this.tween = {
      start: performance.now(),
      dur: Math.max(1, dur),
      fromPos: this.camera.position.clone(),
      toPos: toPos.clone(),
      fromTarget: this.controls.target.clone(),
      toTarget: toTarget.clone(),
    };
    this.controls.autoRotate = false;
  }

  private focusNode(id: string): void {
    const idx = this.nodeIndex.get(id);
    if (idx === undefined) return;
    const node = this.nodes[idx];
    const target = new THREE.Vector3(node.pos[0], node.pos[1], node.pos[2]);
    const dir = this.camera.position.clone().sub(this.controls.target);
    if (dir.lengthSq() < 1e-6) dir.set(0, 0.2, 1);
    dir.normalize();
    // Code/module layouts are 3D lobes: keep the camera far enough to show the
    // whole local cluster instead of zooming onto a single dot. In Both mode a
    // memory focus also keeps the outer module ring in view so the single
    // touches bridge remains visible.
    const hasModules = this.nodes.some((n) => n.layer === 'module');
    const distance =
      node.layer === 'code' || node.layer === 'module' ? 3.05 : hasModules ? 2.9 : 1.85;
    // The Inspector covers the right side while a file is open: aim slightly to
    // its right so the lens sits in the free area between the two panels.
    if (node.layer === 'code') {
      target.add(new THREE.Vector3().crossVectors(this.camera.up, dir).normalize().multiplyScalar(0.1));
    }
    const toPos = target.clone().add(dir.multiplyScalar(distance));
    this.startTween(toPos, target, this.reducedMotion ? 1 : 720);
  }

  setLinked(id: string | null): void {
    if (this.linkedId === id) return;
    this.linkedId = id;
    this.wake();
  }

  /** Both mode: frame two linked nodes (memory + touched module) inside the
   *  visible canvas between the left navigator and the right Inspector. */
  framePair(ids: [string, string]): void {
    if (this.disposed) return;
    const p1 = this.nodes[this.nodeIndex.get(ids[0]) ?? -1];
    const p2 = this.nodes[this.nodeIndex.get(ids[1]) ?? -1];
    if (!p1 || !p2) return;
    const w = Math.max(1, this.width);
    const h = Math.max(1, this.height);
    this.refreshSafeBounds();
    // `safe` holds canvas coordinates of the free rectangle, not insets.
    const { left, right, top, bottom } = this.safe;
    const safeW = Math.max(140, right - left);
    const safeH = Math.max(140, bottom - top);
    // Measure and shift along the camera's own axes, so a rotated view frames too.
    const dir = this.camera.position.clone().sub(this.controls.target);
    if (dir.lengthSq() < 1e-6) dir.set(0.074, 0.116, 0.99);
    dir.normalize();
    const camRight = new THREE.Vector3().crossVectors(this.camera.up, dir).normalize();
    const camUp = new THREE.Vector3().crossVectors(dir, camRight);
    const a = new THREE.Vector3(...p1.pos);
    const b = new THREE.Vector3(...p2.pos);
    const span = b.clone().sub(a);
    const dx = Math.abs(span.dot(camRight));
    const dy = Math.abs(span.dot(camUp));
    const tanHalf = Math.tan((FOV * Math.PI) / 360);
    const homeDist = HOME_POS.distanceTo(HOME_TARGET);
    const sHome = h / (2 * tanHalf * homeDist);
    // Reserve room for the memory chip and module label on each side.
    const sFitX = Math.max(60, safeW - 230) / Math.max(0.05, dx);
    const sFitY = Math.max(60, safeH - 90) / Math.max(0.05, dy);
    const fit = Math.max(80, Math.min(sHome, sFitX, sFitY));
    const distance = clamp(h / (2 * tanHalf * fit), 2.6, 8.6);
    const s = h / (2 * tanHalf * distance);
    // Shift the camera target so the pair midpoint lands at the safe-area center.
    const target = a
      .add(b)
      .multiplyScalar(0.5)
      .addScaledVector(camRight, -((left + right) / 2 - w / 2) / s)
      .addScaledVector(camUp, -(h / 2 - (top + bottom) / 2) / s);
    const toPos = target.clone().add(dir.multiplyScalar(distance));
    this.startTween(toPos, target, this.reducedMotion ? 1 : 720);
  }

  /** Screen-space picking with a generous 18 px slop: forgiving on desktop
   *  and reliable when nodes overlap in a 3D perspective projection. */
  private pickAt(clientX: number, clientY: number): string | null {
    if (!this.neurons || this.nodes.length === 0) return null;
    const rect = this.renderer.domElement.getBoundingClientRect();
    if (rect.width === 0 || rect.height === 0) return null;
    const x = clientX - rect.left;
    const y = clientY - rect.top;
    if (!this.visibleFlags.length) return null;
    const v = new THREE.Vector3();
    const camSpace = new THREE.Vector3();
    const HIT_RADIUS = 18;
    let bestId: string | null = null;
    let bestScore = Infinity;
    for (let i = 0; i < this.nodes.length; i++) {
      if (!this.visibleFlags[i]) continue;
      const node = this.nodes[i];
      v.set(node.pos[0], node.pos[1], node.pos[2]).project(this.camera);
      if (v.z <= -1 || v.z >= 1) continue;
      const px = (v.x * 0.5 + 0.5) * rect.width;
      const py = (-v.y * 0.5 + 0.5) * rect.height;
      const slop = HIT_RADIUS + (node.layer === 'module' ? 6 : 0);
      const d = Math.hypot(px - x, py - y);
      if (d > slop) continue;
      camSpace.set(node.pos[0], node.pos[1], node.pos[2]).applyMatrix4(this.camera.matrixWorldInverse);
      const depth = Math.max(0.6, -camSpace.z);
      // Prefer the node nearest the cursor; break near-ties with the front-most
      // node so overlapping 3D neurons still pick the one on top.
      const score = Math.max(0, d - (node.layer === 'module' ? 6 : 0)) + Math.max(0, depth - 2.2) * 4;
      if (score < bestScore) {
        bestScore = score;
        bestId = node.id;
      }
    }
    return bestId;
  }

  // -------------------------------------------------------------- events

  private onPointerMove = (event: PointerEvent): void => {
    const rect = this.container.getBoundingClientRect();
    this.pointerClient.x = event.clientX - rect.left;
    this.pointerClient.y = event.clientY - rect.top;
    this.hoverDirty = true;
    this.wake();
    if (this.dragging) {
      this.tooltip.style.display = 'none';
    }
  };

  private onPointerDown = (event: PointerEvent): void => {
    if (event.button !== 0) return;
    this.dragging = true;
    this.downX = event.clientX;
    this.downY = event.clientY;
    this.renderer.domElement.style.cursor = 'grabbing';
  };

  private onPointerUp = (event: PointerEvent): void => {
    if (!this.dragging) return;
    this.dragging = false;
    const moved = Math.hypot(event.clientX - this.downX, event.clientY - this.downY);
    this.renderer.domElement.style.cursor = 'grab';
    if (moved > 5) {
      this.hoverDirty = true;
      return;
    }
    // A click (not a drag): select the neuron under the cursor or clear selection.
    const id = this.pickAt(event.clientX, event.clientY);
    this.cb.onSelect(id);
  };

  private onPointerLeave = (): void => {
    this.hoverDirty = false;
    if (!this.hoverFromUi) this.setHovered(null);
    this.tooltip.style.display = 'none';
  };

  private onDoubleClick = (event: MouseEvent): void => {
    const id = this.pickAt(event.clientX, event.clientY);
    if (!id) return;
    this.cb.onSelect(id);
    this.focusNode(id);
  };

  private onControlsStart = (): void => {
    if (this.tween) this.tween = null;
    if (this.autoRotate) {
      this.autoRotate = false;
      this.controls.autoRotate = false;
      this.cb.onAutoRotatePause();
    }
  };

  // -------------------------------------------------------------- sizing & loop

  private resize(): void {
    if (this.disposed) return;
    const w = Math.max(1, this.container.clientWidth);
    const h = Math.max(1, this.container.clientHeight);
    if (w === this.width && h === this.height) return;
    this.width = w;
    this.height = h;
    this.camera.aspect = w / h;
    this.camera.updateProjectionMatrix();
    this.renderer.setSize(w, h, false);
    this.composer.setSize(w, h);
    this.bloomPass.setSize(w, h);
    this.safeCheckedAt = -1;
  }

  /** Measure actual overlay panels so labels/chips never sit underneath them. */
  private refreshSafeBounds(): void {
    const w = Math.max(1, this.width);
    const h = Math.max(1, this.height);
    const base = this.container.getBoundingClientRect();
    let left = 12;
    let right = Math.max(12, w - 12);
    let top = 12;
    let bottom = Math.max(12, h - 12);
    const view = this.container.closest('.brain-view');
    const avoid: LabelRect[] = [];
    if (view) {
      const rectOf = (sel: string): DOMRect | null => {
        const el = view.querySelector<HTMLElement>(sel);
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return r.width > 0 && r.height > 0 ? r : null;
      };
      const addAvoid = (r: DOMRect | null, pad = 6) => {
        if (!r) return;
        avoid.push({
          x1: r.left - base.left - pad,
          y1: r.top - base.top - pad,
          x2: r.right - base.left + pad,
          y2: r.bottom - base.top + pad,
        });
      };
      const legend = rectOf('.brain-legend');
      if (legend) left = Math.max(left, legend.right - base.left + 10);
      addAvoid(legend);
      const inspector = rectOf('.brain-inspector');
      if (inspector) right = Math.min(right, inspector.left - base.left - 10);
      addAvoid(inspector);
      const header = rectOf('.brain-top-left');
      if (header) top = Math.max(top, header.bottom - base.top + 6);
      addAvoid(header, 4);
      addAvoid(rectOf('.brain-top-right'), 4);
      const dock = rectOf('.brain-dock');
      if (dock) bottom = Math.min(bottom, dock.top - base.top - 8);
      addAvoid(dock, 4);
      const hint = rectOf('.brain-hint');
      if (hint) bottom = Math.min(bottom, hint.top - base.top - 8);
      addAvoid(hint, 4);
    }
    this.avoidRects = avoid;
    const safeLeft = clamp(left, 0, Math.max(0, w - 40));
    const safeTop = clamp(top, 0, Math.max(0, h - 40));
    this.safe = {
      left: safeLeft,
      right: clamp(right, safeLeft + 40, w),
      top: safeTop,
      bottom: clamp(bottom, safeTop + 40, h),
    };
  }

  private applyPixelRatio(pr: number): void {
    this.pixelRatio = pr;
    this.renderer.setPixelRatio(pr);
    this.composer.setPixelRatio(pr);
    this.composer.setSize(this.width, this.height);
    this.bloomPass.setSize(this.width, this.height);
    this.brainUniforms.uPixelRatio.value = pr;
    this.starUniforms.uPixelRatio.value = pr;
    if (this.haloUniforms) this.haloUniforms.uPixelRatio.value = pr;
    if (this.pulseUniforms) this.pulseUniforms.uPixelRatio.value = pr;
  }

  private frame = (nowMs: number): void => {
    if (this.disposed) return;
    this.raf = requestAnimationFrame(this.frame);
    if (document.hidden) return;
    const gap = this.frameGap(nowMs);
    if (gap > 0 && nowMs - this.lastRender < gap - 5) return;
    this.lastRender = nowMs;

    this.timer.update(nowMs);
    const dt = clamp(this.timer.getDelta(), 0, gap > 0 ? 0.13 : 0.05);
    this.elapsed += dt * (this.reducedMotion ? 0.45 : 1);

    // Camera tween (intro / focus / reset)
    if (this.tween) {
      const t = clamp((nowMs - this.tween.start) / this.tween.dur, 0, 1);
      const e = easeInOutCubic(t);
      this.camera.position.lerpVectors(this.tween.fromPos, this.tween.toPos, e);
      this.controls.target.lerpVectors(this.tween.fromTarget, this.tween.toTarget, e);
      if (t >= 1) {
        this.tween = null;
        this.controls.enabled = true;
        this.controls.autoRotate = this.autoRotate;
      }
    } else if (this.autoRotate && !this.controls.autoRotate) {
      this.controls.autoRotate = true;
    }

    this.controls.update(dt);

    // Hover raycast (only when the pointer moved, throttled for large graphs).
    if (this.hoverDirty && !this.dragging && nowMs - this.lastHoverPick >= 50) {
      this.hoverDirty = false;
      this.lastHoverPick = nowMs;
      const id = this.pickAt(
        this.renderer.domElement.getBoundingClientRect().left + this.pointerClient.x,
        this.renderer.domElement.getBoundingClientRect().top + this.pointerClient.y,
      );
      this.hoverFromUi = false;
      this.setHovered(id);
      this.renderer.domElement.style.cursor = id ? 'pointer' : 'grab';
    }

    // Shader clocks + slow atmospheric motion
    this.brainUniforms.uTime.value = this.elapsed;
    this.starUniforms.uTime.value = this.elapsed * 0.6;
    if (this.haloUniforms) this.haloUniforms.uTime.value = this.elapsed;
    if (this.pulseUniforms) this.pulseUniforms.uTime.value = this.elapsed;
    for (const ring of this.orbitRings) {
      const base = ring.userData.baseRot as [number, number, number];
      const phase = ring.userData.phase as number;
      const speed = ring.userData.speed as number;
      ring.rotation.x = base[0] + Math.sin(this.elapsed * speed + phase) * 0.045;
      ring.rotation.y = base[1] + Math.cos(this.elapsed * speed * 0.8 + phase) * 0.07;
    }
    for (const sprite of this.glowSprites) {
      const baseOpacity = (sprite.userData.baseOpacity as number) ?? 0.2;
      const mat = sprite.material as THREE.SpriteMaterial;
      mat.opacity = baseOpacity * (0.86 + 0.14 * Math.sin(this.elapsed * 0.45 + sprite.position.x * 3));
    }

    // Selection ring pulse
    if (this.ring && this.ringMat) {
      const node = this.selectedId ? this.nodes[this.nodeIndex.get(this.selectedId) ?? -1] : undefined;
      if (node && !this.isHidden(node)) {
        this.ring.visible = true;
        this.ring.position.set(node.pos[0], node.pos[1], node.pos[2]);
        this.ring.quaternion.copy(this.camera.quaternion);
        const base = Math.max(0.05, this.nodeRadius(node) * 2.9);
        const pulse = 1 + 0.06 * Math.sin(this.elapsed * 3.1);
        this.ring.scale.setScalar(base * pulse);
        if (node.color) this.ringMat.color.set(node.color);
        else {
          const c = this.regionColors.get(node.region);
          if (c) this.ringMat.color.copy(c);
        }
        this.ringMat.color.lerp(this.whiteColor, 0.35);
        this.ringMat.opacity = 0.55 + 0.15 * Math.sin(this.elapsed * 3.1);
      } else {
        this.ring.visible = false;
      }
    }

    this.updateOverlay();

    this.composer.render(dt);

    // Adaptive quality: drop pixel ratio a notch if the frame budget is exceeded.
    // Deliberately slow idle frames say nothing about the GPU.
    if (gap > 0) return;
    this.frameAccum += dt;
    this.frameCount++;
    if (this.frameCount >= 50) {
      const avg = this.frameAccum / this.frameCount;
      this.frameAccum = 0;
      this.frameCount = 0;
      if (avg > 0.028 && this.pixelRatio > 1 && this.perfChecks < 3) {
        this.perfChecks++;
        this.applyPixelRatio(Math.max(1, this.pixelRatio - 0.25));
      }
    }
  };

  private updateOverlay(): void {
    const w = this.width;
    const h = this.height;
    const nowMs = performance.now();
    if (this.safeCheckedAt < 0 || nowMs - this.safeCheckedAt > 250) {
      this.safeCheckedAt = nowMs;
      this.refreshSafeBounds();
    }
    const safe = this.safe;
    const v = new THREE.Vector3();

    const project = (pos: [number, number, number] | THREE.Vector3): { x: number; y: number; visible: boolean } => {
      if (Array.isArray(pos)) v.set(pos[0], pos[1], pos[2]);
      else v.copy(pos);
      v.project(this.camera);
      const x = (v.x * 0.5 + 0.5) * w;
      const y = (-v.y * 0.5 + 0.5) * h;
      const visible = v.z > -1 && v.z < 1 && x > -30 && x < w + 30 && y > -20 && y < h + 20;
      return { x, y, visible };
    };

    const placed: LabelRect[] = [];

    // Selected chip
    const selNode = this.selectedId ? this.nodes[this.nodeIndex.get(this.selectedId) ?? -1] : undefined;
    if (selNode && !this.isHidden(selNode)) {
      const p = project(selNode.pos);
      if (p.visible) {
        this.selectedChip.style.display = 'flex';
        const chipMaxStyle = `${Math.max(72, Math.floor(safe.right - safe.left))}px`;
        if (this.selectedChip.style.maxWidth !== chipMaxStyle) {
          this.selectedChip.style.maxWidth = chipMaxStyle;
          this.chipSize = [0, 0];
        }
        if (this.chipSize[0] === 0) {
          this.chipSize = [this.selectedChip.offsetWidth, this.selectedChip.offsetHeight];
        }
        const [cw, ch] = this.chipSize;
        const chipX = clamp(p.x, safe.left + cw / 2, Math.max(safe.left + cw / 2, safe.right - cw / 2));
        const chipY = clamp(p.y, safe.top + ch * 1.9 + 4, Math.max(safe.top + ch * 1.9 + 4, safe.bottom));
        this.selectedChip.style.transform = `translate3d(${chipX.toFixed(1)}px, ${chipY.toFixed(1)}px, 0) translate(-50%, -190%)`;
        placed.push({ x1: chipX - cw / 2, y1: chipY - ch * 1.9, x2: chipX + cw / 2, y2: chipY - ch * 0.9 });
      } else {
        this.selectedChip.style.display = 'none';
      }
    } else {
      this.selectedChip.style.display = 'none';
    }

    // Region names give way to the selected memory and the folder it is about.
    const reserved: LabelRect[] = [...placed];
    const linkedNode = this.linkedId ? this.nodes[this.nodeIndex.get(this.linkedId) ?? -1] : undefined;
    if (linkedNode && this.showLabels) {
      const p = project(linkedNode.pos);
      if (p.visible) reserved.push({ x1: p.x - 90, y1: p.y - 40, x2: p.x + 90, y2: p.y - 10 });
    }

    // Region labels belong to the memory brain; around a focused file the few
    // linked memories are satellites, not anatomy.
    const hasMemory =
      this.nodes.some((node) => node.layer !== 'code' && node.layer !== 'module') &&
      !this.nodes.some((node) => node.layer === 'code');

    for (const region of REGIONS) {
      const el = this.regionEls.get(region);
      if (!el) continue;
      if (!hasMemory || !this.showLabels || this.hiddenRegions.has(region)) {
        el.style.display = 'none';
        continue;
      }
      const p = project(REGION_ANCHOR[region]);
      if (!p.visible) {
        el.style.display = 'none';
        continue;
      }
      const half = 18 + (this.labels?.regionNames[region].length ?? 8) * 4.2;
      const rect = { x1: p.x - half, y1: p.y - 32, x2: p.x + half, y2: p.y - 9 };
      if (reserved.some((r) => rect.x2 > r.x1 && rect.x1 < r.x2 && rect.y2 > r.y1 && rect.y1 < r.y2)) {
        el.style.display = 'none';
        continue;
      }
      el.style.display = 'flex';
      el.style.transform = `translate3d(${p.x.toFixed(1)}px, ${p.y.toFixed(1)}px, 0) translate(-50%, -140%)`;
      placed.push(rect);
    }

    // 2D clickable DOM labels for code/module nodes. Priority-first placement
    // with rectangle collision culling; file labels are capped so a focused
    // folder never becomes a wall of text.
    const candidates: Array<{
      el: HTMLButtonElement;
      node: GraphNode;
      x: number;
      y: number;
      priority: number;
      forced: boolean;
    }> = [];
    for (const label of this.nodeLabels) {
      const node = this.nodes[this.nodeIndex.get(label.id) ?? -1];
      if (
        !node ||
        !this.showLabels ||
        this.isHidden(node) ||
        node.id === this.selectedId ||
        !this.labelLayer.contains(label.el)
      ) {
        label.el.style.display = 'none';
        continue;
      }
      const p = project(node.pos);
      if (!p.visible || p.x < 6 || p.x > w - 6 || p.y < 8 || p.y > h - 8) {
        label.el.style.display = 'none';
        continue;
      }
      const hovered = node.id === this.hoveredId;
      const highlighted = Boolean(this.highlightIds?.has(node.id)) || node.id === this.linkedId;
      const inLens = Boolean(this.lensIds?.has(node.id));
      label.el.classList.toggle('is-dim', this.lensIds !== null && !inLens);
      const priority = hovered || highlighted ? 0 : inLens ? 1 : node.layer === 'code' ? 3 : 2;
      candidates.push({ el: label.el, node, x: p.x, y: p.y, priority, forced: hovered || highlighted });
    }
    candidates.sort(
      (a, b) =>
        a.priority - b.priority ||
        (b.node.importance ?? 0) - (a.node.importance ?? 0) ||
        a.node.title.localeCompare(b.node.title),
    );
    const collidesWithPlaced = (rect: LabelRect) =>
      placed.some(
        (r) => !(rect.x2 + 4 < r.x1 || rect.x1 - 4 > r.x2 || rect.y2 + 4 < r.y1 || rect.y1 - 4 > r.y2),
      );
    // In the 3D cloud neighbouring folders can project near each other, so try a
    // few nearby anchor offsets. When none is free the label is hidden rather than
    // stacked on another one; hovering the neuron or its list row brings it back.
    const MODULE_OFFSETS: Array<[number, number]> = [
      [0, 0],
      [0, 50],
      [-54, 0],
      [54, 0],
      [-38, 50],
      [38, 50],
      [0, -28],
      [0, 78],
    ];
    let shownFileLabels = 0;
    for (const candidate of candidates) {
      const isModule = candidate.node.layer === 'module';
      if (!isModule && !candidate.forced && shownFileLabels >= MAX_FILE_LABELS) {
        candidate.el.style.display = 'none';
        continue;
      }
      const name = candidate.node.shortName ?? candidate.node.title;
      const meta =
        isModule && this.labels ? this.labels.fileCount(candidate.node.fileCount ?? 0) : '';
      const bw = clamp(
        24 +
          Math.min(name.length, 34) * 6.5 +
          (isModule ? 8 + Math.min(meta.length, 12) * 5.4 : 0) +
          (candidate.node.memoryCount ? 20 : 0),
        42,
        252,
      );
      const bh = isModule ? 26 : 22;
      const rectAt = (dx: number, dy: number) => {
        const x = candidate.x + dx;
        const y = candidate.y + dy;
        return { x1: x - bw / 2, y1: y - 12 - bh, x2: x + bw / 2, y2: y - 12 };
      };
      let dx = 0;
      let dy = 0;
      let rect = rectAt(0, 0);
      if (isModule) {
        const hitsPanel = (r: LabelRect) =>
          this.avoidRects.some(
            (a) => !(r.x2 < a.x1 || r.x1 > a.x2 || r.y2 < a.y1 || r.y1 > a.y2),
          );
        const fits = (r: LabelRect) =>
          r.x1 >= 4 && r.x2 <= w - 4 && r.y1 >= 4 && r.y2 <= h - 4 && !hitsPanel(r);
        const option = MODULE_OFFSETS.find(([ox, oy]) => {
          const r = rectAt(ox, oy);
          return !collidesWithPlaced(r) && fits(r);
        });
        if (option) {
          dx = option[0];
          dy = option[1];
          rect = rectAt(dx, dy);
        } else if (!candidate.forced) {
          candidate.el.style.display = 'none';
          continue;
        } else if (bw > safe.right - safe.left + 1) {
          candidate.el.style.display = 'none';
          continue;
        } else {
          // A forced label (hover/linked module) is clamped into the safe lane
          // instead of falling back over the navigator or Inspector.
          const half = bw / 2;
          const lo = safe.left + half;
          const hi = safe.right - half;
          const nx = hi >= lo ? clamp(candidate.x, lo, hi) : (safe.left + safe.right) / 2;
          const ny = clamp(
            candidate.y,
            16 + bh,
            Math.max(16 + bh, Math.min(h - 12, safe.bottom + 12)),
          );
          dx = nx - candidate.x;
          dy = ny - candidate.y;
          rect = rectAt(dx, dy);
        }
        placed.push(rect);
      } else {
        const hitsPanel = (r: LabelRect) =>
          this.avoidRects.some(
            (a) => !(r.x2 < a.x1 || r.x1 > a.x2 || r.y2 < a.y1 || r.y1 > a.y2),
          );
        const bad =
          collidesWithPlaced(rect) ||
          hitsPanel(rect) ||
          rect.x1 < 4 ||
          rect.x2 > w - 4 ||
          rect.y1 < 4 ||
          rect.y2 > h - 4;
        if (bad && !candidate.forced) {
          const half = bw / 2;
          if (bw > safe.right - safe.left + 1) {
            candidate.el.style.display = 'none';
            continue;
          }
          const nx = clamp(candidate.x, safe.left + half, Math.max(safe.left + half, safe.right - half));
          const ny = clamp(
            candidate.y,
            16 + bh,
            Math.max(16 + bh, Math.min(h - 12, safe.bottom + 12)),
          );
          const next = rectAt(nx - candidate.x, ny - candidate.y);
          const nextBad =
            collidesWithPlaced(next) ||
            hitsPanel(next) ||
            next.x1 < 4 ||
            next.x2 > w - 4 ||
            next.y1 < 4 ||
            next.y2 > h - 4;
          if (nextBad) {
            candidate.el.style.display = 'none';
            continue;
          }
          dx = nx - candidate.x;
          dy = ny - candidate.y;
          rect = next;
        }
        placed.push(rect);
      }
      candidate.el.style.display = 'inline-flex';
      candidate.el.style.transform = `translate3d(${(candidate.x + dx).toFixed(1)}px, ${(candidate.y + dy).toFixed(1)}px, 0) translate(-50%, -140%)`;
      if (!isModule) shownFileLabels++;
    }

    // Hover tooltip
    const hoverNode = !this.dragging && !this.hoverFromUi && this.hoveredId ? this.nodes[this.nodeIndex.get(this.hoveredId) ?? -1] : undefined;
    if (hoverNode && hoverNode.id !== this.selectedId) {
      this.tooltip.style.display = 'block';
      const tw = this.tooltip.offsetWidth || 220;
      const th = this.tooltip.offsetHeight || 64;
      let x = this.pointerClient.x + 18;
      let y = this.pointerClient.y - th - 12;
      if (x + tw > safe.right) x = this.pointerClient.x - tw - 18;
      if (y < safe.top) y = this.pointerClient.y + 20;
      x = clamp(x, safe.left, Math.max(safe.left, safe.right - tw));
      y = clamp(y, safe.top, Math.max(safe.top, safe.bottom - th));
      this.tooltip.style.transform = `translate3d(${x.toFixed(1)}px, ${y.toFixed(1)}px, 0)`;
    } else {
      this.tooltip.style.display = 'none';
    }
  }
}

// ---------------------------------------------------------------------------
// React wrapper
// ---------------------------------------------------------------------------

const NO_EDGES: GraphEdge[] = [];

export function BrainScene(props: BrainSceneProps) {
  const { t } = useI18n();
  const mountRef = useRef<HTMLDivElement>(null);
  const engineRef = useRef<BrainEngine | null>(null);
  const [failed, setFailed] = useState(false);
  const callbacksRef = useRef({ onSelect: props.onSelect, onAutoRotatePause: props.onAutoRotatePause });
  callbacksRef.current.onSelect = props.onSelect;
  callbacksRef.current.onAutoRotatePause = props.onAutoRotatePause;

  const {
    nodes, edges, selectedId, hiddenRegions, showSemantic, showLabels,
    autoRotate, highlightIds, labels, focusNonce, resetNonce, framePair, hoverRef,
  } = props;
  const lensEdges = props.lensEdges ?? NO_EDGES;

  // Mount / unmount the WebGL engine once (dispose makes StrictMode double-mount safe).
  useEffect(() => {
    const mount = mountRef.current;
    if (!mount) return;
    let engine: BrainEngine | null = null;
    try {
      engine = new BrainEngine(mount, {
        onSelect: (id) => callbacksRef.current.onSelect(id),
        onAutoRotatePause: () => callbacksRef.current.onAutoRotatePause(),
        onError: () => setFailed(true),
      });
      engineRef.current = engine;
      if (hoverRef) hoverRef.current = (id) => engineRef.current?.setUiHover(id);
      setFailed(false);
    } catch (err) {
      setFailed(true);
      void normalizeError(err);
    }
    return () => {
      engineRef.current = null;
      if (hoverRef) hoverRef.current = null;
      engine?.dispose();
    };
  }, [hoverRef]);

  useEffect(() => {
    engineRef.current?.setGraph(nodes, edges);
  }, [nodes, edges]);

  useEffect(() => {
    engineRef.current?.setLensEdges(lensEdges);
  }, [lensEdges]);

  useEffect(() => {
    engineRef.current?.setSelected(selectedId);
  }, [selectedId]);

  useEffect(() => {
    engineRef.current?.setHiddenRegions(hiddenRegions);
  }, [hiddenRegions]);

  useEffect(() => {
    engineRef.current?.setShowSemantic(showSemantic);
  }, [showSemantic]);

  useEffect(() => {
    engineRef.current?.setShowLabels(showLabels);
  }, [showLabels]);

  useEffect(() => {
    engineRef.current?.setAutoRotate(autoRotate);
  }, [autoRotate]);

  useEffect(() => {
    engineRef.current?.setHighlight(highlightIds);
  }, [highlightIds]);

  useEffect(() => {
    engineRef.current?.setLabels(labels);
  }, [labels]);

  const firstFocus = useRef(true);
  useEffect(() => {
    if (firstFocus.current) {
      firstFocus.current = false;
      return;
    }
    engineRef.current?.focusSelected();
  }, [focusNonce]);

  const firstReset = useRef(true);
  useEffect(() => {
    if (firstReset.current) {
      firstReset.current = false;
      return;
    }
    engineRef.current?.resetView();
  }, [resetNonce]);

  // Both: frame the selected memory + linked module pair; clearing the
  // selection restores the full brain + orbit view.
  const framePairKey = framePair ? framePair.join('|') : null;
  const prevFramePair = useRef<string | null>(null);
  useEffect(() => {
    engineRef.current?.setLinked(framePair?.[1] ?? null);
    if (framePairKey && framePair) {
      engineRef.current?.framePair(framePair);
    } else if (prevFramePair.current) {
      engineRef.current?.resetView();
    }
    prevFramePair.current = framePairKey;
    // framePair is represented by framePairKey; avoid re-tweening on new arrays.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [framePairKey]);

  return (
    <div
      id="brain-scene-panel"
      role="tabpanel"
      aria-labelledby={props.panelLabelledBy}
      className="brain-scene"
    >
      <div ref={mountRef} className="brain-scene-mount" />
      <div className="brain-atmosphere" aria-hidden="true" />
      <div className="brain-vignette" aria-hidden="true" />
      {failed && (
        <div className="brain-scene-fallback" role="status">
          <p>{t('brain.webglError')}</p>
        </div>
      )}
    </div>
  );
}
