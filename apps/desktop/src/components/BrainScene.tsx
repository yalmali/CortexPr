import { useEffect, useRef, useState } from 'react';
import * as THREE from 'three';
import { OrbitControls } from 'three/examples/jsm/controls/OrbitControls.js';
import { EffectComposer } from 'three/examples/jsm/postprocessing/EffectComposer.js';
import { RenderPass } from 'three/examples/jsm/postprocessing/RenderPass.js';
import { UnrealBloomPass } from 'three/examples/jsm/postprocessing/UnrealBloomPass.js';
import { OutputPass } from 'three/examples/jsm/postprocessing/OutputPass.js';
import { useI18n } from '../i18n';
import { REGIONS, REGION_ANCHOR, REGION_COLOR, relationColor, statusTone } from '../theme';
import type { GraphEdge, GraphNode, Region } from '../types';
import { clamp, normalizeError } from '../utils';

export interface SceneLabels {
  regionNames: Record<Region, string>;
  kindName: (kind: string) => string;
  statusName: (status: string) => string;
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
  onSelect: (id: string | null) => void;
  onAutoRotatePause: () => void;
}

// ---------------------------------------------------------------------------
// Constants & pure helpers
// ---------------------------------------------------------------------------

const HOME_POS = new THREE.Vector3(0.34, 0.46, 3.6);
const HOME_TARGET = new THREE.Vector3(0, -0.05, -0.06);
const INTRO_POS = new THREE.Vector3(1.95, 1.2, 5.9);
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
    float a = smoothstep(0.5, 0.04, d);
    gl_FragColor = vec4(vColor, a * vAlpha);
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
    float glow = pow(core, 3.3);
    gl_FragColor = vec4(vColor, glow * vAlpha);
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
// Engine
// ---------------------------------------------------------------------------

interface EngineCallbacks {
  onSelect: (id: string | null) => void;
  onAutoRotatePause: () => void;
  onError: (message: string) => void;
}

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
  private raycaster = new THREE.Raycaster();
  private pointer = new THREE.Vector2(-10, -10);
  private pointerClient = { x: -999, y: -999 };
  private clock = new THREE.Clock();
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
  private tooltip: HTMLDivElement;
  private tooltipDot: HTMLSpanElement;
  private tooltipMeta: HTMLDivElement;
  private tooltipTitle: HTMLDivElement;
  private tooltipStatus: HTMLSpanElement;

  // scene objects
  private brainPoints: THREE.Points;
  private brainUniforms: { uTime: { value: number }; uPixelRatio: { value: number }; uOpacity: { value: number } };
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
  private semanticLines: THREE.LineSegments | null = null;
  private ring: THREE.Mesh | null = null;
  private ringMat: THREE.MeshBasicMaterial | null = null;

  // graph state
  private nodes: GraphNode[] = [];
  private edges: GraphEdge[] = [];
  private nodeIndex = new Map<string, number>();
  private regionColors = new Map<string, THREE.Color>();
  private hiddenRegions = new Set<Region>();
  private highlightIds: Set<string> | null = null;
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
  private tween: CameraTween | null = null;
  private dummy = new THREE.Object3D();
  private tmpColor = new THREE.Color();
  private whiteColor = new THREE.Color(0xffffff);
  private fallbackColor = new THREE.Color('#8b94b0');
  private visibleFlags: boolean[] = [];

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
    this.renderer.setClearColor(0x05060d, 1);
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
      uOpacity: { value: this.reducedMotion ? 0.36 : 0.46 },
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

    // Post-processing: bloom + output.
    this.composer = new EffectComposer(this.renderer);
    this.composer.setPixelRatio(this.pixelRatio);
    this.composer.addPass(new RenderPass(this.scene, this.camera));
    this.bloomPass = new UnrealBloomPass(new THREE.Vector2(1, 1), 0.68, 0.42, 0.22);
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

    this.resizeObs = new ResizeObserver(() => this.resize());
    this.resizeObs.observe(container);
    this.resize();
    this.raf = requestAnimationFrame(this.frame);
  }

  // -------------------------------------------------------------- public API

  setGraph(nodes: GraphNode[], edges: GraphEdge[]): void {
    if (this.disposed) return;
    this.nodes = nodes;
    this.edges = edges;
    this.nodeIndex = new Map(nodes.map((n, i) => [n.id, i]));
    this.hoveredId = null;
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

    this.applyStyle();
  }

  setSelected(id: string | null): void {
    if (this.selectedId === id) return;
    this.selectedId = id;
    this.applyStyle();
  }

  setHiddenRegions(regions: Set<Region>): void {
    this.hiddenRegions = new Set(regions);
    this.applyStyle();
  }

  setHighlight(ids: Set<string> | null): void {
    this.highlightIds = ids && ids.size > 0 ? ids : null;
    this.applyStyle();
  }

  setShowSemantic(show: boolean): void {
    this.showSemantic = show;
    if (this.semanticLines) this.semanticLines.visible = show;
    this.applyStyle();
  }

  setShowLabels(show: boolean): void {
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
    this.resizeObs.disconnect();
    const dom = this.renderer.domElement;
    dom.removeEventListener('pointermove', this.onPointerMove);
    dom.removeEventListener('pointerdown', this.onPointerDown);
    dom.removeEventListener('pointerleave', this.onPointerLeave);
    dom.removeEventListener('dblclick', this.onDoubleClick);
    window.removeEventListener('pointerup', this.onPointerUp);
    window.removeEventListener('pointercancel', this.onPointerUp);
    this.controls.removeEventListener('start', this.onControlsStart);
    this.controls.dispose();
    this.disposeGraphObjects();
    // Brain cloud
    this.scene.remove(this.brainPoints);
    this.brainPoints.geometry.dispose();
    (this.brainPoints.material as THREE.Material).dispose();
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

  private disposeGraphObjects(): void {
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
    if (this.ring) {
      this.scene.remove(this.ring);
      this.ring.geometry.dispose();
      this.ringMat?.dispose();
      this.ring = null;
      this.ringMat = null;
    }
  }

  private isHidden(node: GraphNode): boolean {
    return this.hiddenRegions.has(node.region);
  }

  private isLit(node: GraphNode): boolean {
    const hl = this.highlightIds;
    if (!hl) return true;
    return hl.has(node.id) || node.id === this.selectedId;
  }

  private nodeRadius(node: GraphNode): number {
    return 0.0065 + 0.0095 * Math.sqrt(clamp(node.importance, 0, 1)) + 0.0009 * Math.min(node.degree, 10);
  }

  private haloBaseSize(node: GraphNode): number {
    return 10 + clamp(node.importance, 0, 1) * 11 + Math.min(node.degree, 10) * 0.65;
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
      const regionColor = this.regionColors.get(node.region) ?? this.fallbackColor;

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

      // Halo
      let hSize = this.haloBaseSize(node);
      let hAlpha = 0.42 + 0.26 * node.importance;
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
          hAlpha = 0.96;
        } else if (hovered) {
          hSize *= 1.25;
          hAlpha = 0.82;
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

  private applyStyle(): void {
    if (this.disposed) return;
    this.applyNodes();
    this.updateLines();
    this.refreshSelectedChip();
    this.refreshTooltip();
  }

  private updateLines(): void {
    // Dispose previous line objects.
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
    if (this.nodes.length === 0) return;

    const explicitPos: number[] = [];
    const explicitCol: number[] = [];
    const semPos: number[] = [];
    const semCol: number[] = [];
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

      const touchesSelection = a.id === this.selectedId || b.id === this.selectedId;
      const litEdge = !hl || (hl.has(a.id) && hl.has(b.id)) || touchesSelection;
      const dim = !litEdge;

      if (edge.semantic) {
        baseColor.copy(semBase);
        let factor = dim ? 0.16 : 0.5;
        if (touchesSelection) factor = 1.15;
        else if (hl && hl.has(a.id) && hl.has(b.id)) factor = 0.95;
        baseColor.multiplyScalar(factor);
        semPos.push(a.pos[0], a.pos[1], a.pos[2], b.pos[0], b.pos[1], b.pos[2]);
        for (let k = 0; k < 2; k++) semCol.push(baseColor.r, baseColor.g, baseColor.b);
        continue;
      }

      baseColor.set(relationColor(edge.relation));
      let factor = dim ? 0.22 : 0.82 + 0.25 * clamp(edge.weight, 0, 1);
      if (touchesSelection) factor = 1.45;
      else if (hl && hl.has(a.id) && hl.has(b.id)) factor = 1.2;
      baseColor.multiplyScalar(factor);

      // Curved (quadratic bezier) line so explicit links read as organic synapses.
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
      const segments = 10;
      let px = ax;
      let py = ay;
      let pz = az;
      for (let s = 1; s <= segments; s++) {
        const t = s / segments;
        const u = 1 - t;
        const qx = u * u * ax + 2 * u * t * cx + t * t * bx;
        const qy = u * u * ay + 2 * u * t * cy + t * t * by;
        const qz = u * u * az + 2 * u * t * cz + t * t * bz;
        explicitPos.push(px, py, pz, qx, qy, qz);
        const col = baseColor;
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
        opacity: 0.85,
        blending: THREE.AdditiveBlending,
        depthWrite: false,
        toneMapped: false,
      });
      this.explicitLines = new THREE.LineSegments(geo, mat);
      this.explicitLines.frustumCulled = false;
      this.explicitLines.renderOrder = 2;
      this.scene.add(this.explicitLines);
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
  }

  private refreshSelectedChip(): void {
    const node = this.selectedId ? this.nodes[this.nodeIndex.get(this.selectedId) ?? -1] : undefined;
    if (!node || !this.labels) {
      this.selectedChip.style.display = 'none';
      return;
    }
    this.selectedChip.style.display = 'flex';
    this.selectedChipDot.style.background = REGION_COLOR[node.region];
    this.selectedChipDot.style.boxShadow = `0 0 10px ${REGION_COLOR[node.region]}`;
    this.selectedChipText.textContent = node.title;
  }

  private refreshTooltip(): void {
    const node = this.hoveredId ? this.nodes[this.nodeIndex.get(this.hoveredId) ?? -1] : undefined;
    if (!node || !this.labels) {
      this.tooltip.style.display = 'none';
      return;
    }
    const labels = this.labels;
    this.tooltipDot.style.background = REGION_COLOR[node.region];
    this.tooltipDot.style.boxShadow = `0 0 9px ${REGION_COLOR[node.region]}`;
    this.tooltipMeta.textContent = `${labels.kindName(node.kind)} · ${Math.round(node.confidence * 100)}%`;
    this.tooltipTitle.textContent = node.title;
    this.tooltipStatus.textContent = labels.statusName(node.status);
    this.tooltipStatus.style.color = TONE_COLOR[statusTone(node.status)] ?? '#8b94b0';
    this.tooltipStatus.style.borderColor = `${TONE_COLOR[statusTone(node.status)] ?? '#8b94b0'}55`;
  }

  private startTween(toPos: THREE.Vector3, toTarget: THREE.Vector3, dur: number): void {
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
    const toPos = target.clone().add(dir.multiplyScalar(1.85));
    this.startTween(toPos, target, this.reducedMotion ? 1 : 720);
  }

  private pickAt(clientX: number, clientY: number): string | null {
    if (!this.neurons || this.nodes.length === 0) return null;
    const rect = this.renderer.domElement.getBoundingClientRect();
    if (rect.width === 0 || rect.height === 0) return null;
    const nx = ((clientX - rect.left) / rect.width) * 2 - 1;
    const ny = -((clientY - rect.top) / rect.height) * 2 + 1;
    this.pointer.set(nx, ny);
    this.raycaster.setFromCamera(this.pointer, this.camera);
    const hits = this.raycaster.intersectObject(this.neurons, false);
    for (const hit of hits) {
      const idx = hit.instanceId;
      if (idx === undefined) continue;
      // Zero-scaled (hidden) instances must never be selectable.
      if (!this.visibleFlags[idx]) continue;
      const node = this.nodes[idx];
      if (node) return node.id;
    }
    return null;
  }

  // -------------------------------------------------------------- events

  private onPointerMove = (event: PointerEvent): void => {
    const rect = this.container.getBoundingClientRect();
    this.pointerClient.x = event.clientX - rect.left;
    this.pointerClient.y = event.clientY - rect.top;
    this.hoverDirty = true;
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
    this.pointer.set(-10, -10);
    if (this.hoveredId !== null) {
      this.hoveredId = null;
      this.applyNodes();
    }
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
  }

  private applyPixelRatio(pr: number): void {
    this.pixelRatio = pr;
    this.renderer.setPixelRatio(pr);
    this.composer.setPixelRatio(pr);
    this.composer.setSize(this.width, this.height);
    this.bloomPass.setSize(this.width, this.height);
    this.brainUniforms.uPixelRatio.value = pr;
    if (this.haloUniforms) this.haloUniforms.uPixelRatio.value = pr;
  }

  private frame = (nowMs: number): void => {
    if (this.disposed) return;
    this.raf = requestAnimationFrame(this.frame);
    if (document.hidden) return;

    const dt = Math.min(0.05, this.clock.getDelta());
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

    this.controls.update();

    // Hover raycast (only when the pointer moved).
    if (this.hoverDirty && !this.dragging) {
      this.hoverDirty = false;
      const id = this.pickAt(
        this.renderer.domElement.getBoundingClientRect().left + this.pointerClient.x,
        this.renderer.domElement.getBoundingClientRect().top + this.pointerClient.y,
      );
      if (id !== this.hoveredId) {
        this.hoveredId = id;
        this.applyNodes();
        this.refreshTooltip();
      }
      this.renderer.domElement.style.cursor = id ? 'pointer' : 'grab';
    }

    // Shader clocks
    this.brainUniforms.uTime.value = this.elapsed;
    if (this.haloUniforms) this.haloUniforms.uTime.value = this.elapsed;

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
        const c = this.regionColors.get(node.region);
        if (c) this.ringMat.color.copy(c).lerp(this.whiteColor, 0.35);
        this.ringMat.opacity = 0.55 + 0.15 * Math.sin(this.elapsed * 3.1);
      } else {
        this.ring.visible = false;
      }
    }

    this.updateOverlay();

    this.composer.render();

    // Adaptive quality: drop pixel ratio a notch if the frame budget is exceeded.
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

    // Region labels
    for (const region of REGIONS) {
      const el = this.regionEls.get(region);
      if (!el) continue;
      if (!this.showLabels || this.hiddenRegions.has(region)) {
        el.style.display = 'none';
        continue;
      }
      const p = project(REGION_ANCHOR[region]);
      if (!p.visible) {
        el.style.display = 'none';
        continue;
      }
      el.style.display = 'flex';
      el.style.transform = `translate3d(${p.x.toFixed(1)}px, ${p.y.toFixed(1)}px, 0) translate(-50%, -140%)`;
    }

    // Selected chip
    const selNode = this.selectedId ? this.nodes[this.nodeIndex.get(this.selectedId) ?? -1] : undefined;
    if (selNode && !this.isHidden(selNode)) {
      const p = project(selNode.pos);
      if (p.visible) {
        this.selectedChip.style.display = 'flex';
        this.selectedChip.style.transform = `translate3d(${p.x.toFixed(1)}px, ${p.y.toFixed(1)}px, 0) translate(-50%, -190%)`;
      } else {
        this.selectedChip.style.display = 'none';
      }
    } else {
      this.selectedChip.style.display = 'none';
    }

    // Hover tooltip
    const hoverNode = !this.dragging && this.hoveredId ? this.nodes[this.nodeIndex.get(this.hoveredId) ?? -1] : undefined;
    if (hoverNode && hoverNode.id !== this.selectedId) {
      this.tooltip.style.display = 'block';
      const tw = this.tooltip.offsetWidth || 220;
      const th = this.tooltip.offsetHeight || 64;
      let x = this.pointerClient.x + 18;
      let y = this.pointerClient.y - th - 12;
      if (x + tw > w - 12) x = this.pointerClient.x - tw - 18;
      if (y < 12) y = this.pointerClient.y + 20;
      x = clamp(x, 10, Math.max(10, w - tw - 10));
      y = clamp(y, 10, Math.max(10, h - th - 10));
      this.tooltip.style.transform = `translate3d(${x.toFixed(1)}px, ${y.toFixed(1)}px, 0)`;
    } else {
      this.tooltip.style.display = 'none';
    }
  }
}

// ---------------------------------------------------------------------------
// React wrapper
// ---------------------------------------------------------------------------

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
    autoRotate, highlightIds, labels, focusNonce, resetNonce,
  } = props;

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
      setFailed(false);
    } catch (err) {
      setFailed(true);
      void normalizeError(err);
    }
    return () => {
      engineRef.current = null;
      engine?.dispose();
    };
  }, []);

  useEffect(() => {
    engineRef.current?.setGraph(nodes, edges);
  }, [nodes, edges]);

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

  return (
    <div className="brain-scene">
      <div ref={mountRef} className="brain-scene-mount" />
      <div className="brain-vignette" aria-hidden="true" />
      {failed && (
        <div className="brain-scene-fallback" role="status">
          <p>{t('brain.webglError')}</p>
        </div>
      )}
    </div>
  );
}
