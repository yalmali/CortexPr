import { useEffect, useRef, useState, type MutableRefObject } from 'react';
import * as THREE from 'three';
import { OrbitControls } from 'three/examples/jsm/controls/OrbitControls.js';
import { EffectComposer } from 'three/examples/jsm/postprocessing/EffectComposer.js';
import { RenderPass } from 'three/examples/jsm/postprocessing/RenderPass.js';
import { UnrealBloomPass } from 'three/examples/jsm/postprocessing/UnrealBloomPass.js';
import { OutputPass } from 'three/examples/jsm/postprocessing/OutputPass.js';
import { LineSegments2 } from 'three/examples/jsm/lines/LineSegments2.js';
import { LineSegmentsGeometry } from 'three/examples/jsm/lines/LineSegmentsGeometry.js';
import { brainAtlas, brainOccluder } from '../brain/atlas';
import { HRA_ENVELOPE } from '../brain/world';
import {
  LAYOUT_VERSION,
  mulberry32,
  SCAFFOLD_DENSE_ITEMS,
  scaffoldPositions,
  somaSatelliteLayout,
  type SomaSatelliteLayout,
} from '../brain/layout';
import {
  ambientPulseEdges,
  ambientWebEdges,
  focusEdges,
  selectionCascade,
} from '../brain/edges';
import {
  BLOOM_BUDGET,
  TONE_MAPPING,
  createEdgeLineMaterial,
  createPulseMaterial,
  createPulseUniforms,
  createSomaMaterial,
  createSomaUniforms,
  type PulseUniforms,
  type SomaUniforms,
} from '../brain/materials';
import {
  installBrainDebug,
  removeBrainDebug,
  type BrainCameraDebug,
  type BrainDebugState,
  type BrainQualityTier,
} from '../brain/debug';
import { useI18n } from '../i18n';
import { REGIONS, REGION_ANCHOR, REGION_COLOR, relationColor, statusTone } from '../theme';
import type { GraphEdge, GraphNode, Region } from '../types';
import { clamp, formatPercent, normalizeError } from '../utils';

export interface SceneLabels {
  regionNames: Record<Region, string>;
  kindName: (kind: string) => string;
  statusName: (status: string) => string;
  codeMeta: (lang: string, lines: number, symbols: number) => string;
  fileCount: (count: number) => string;
  memoryCount: (count: number) => string;
}

/** Named camera presets (Views dock menu). Every preset frames the whole HRA
 *  envelope inside the panel-safe area; layer switches never touch them. */
export type BrainViewPreset = 'fit' | 'lateral-l' | 'lateral-r' | 'anterior' | 'superior';

export interface BrainSceneProps {
  nodes: GraphNode[];
  edges: GraphEdge[];
  selectedId: string | null;
  hiddenRegions: Set<Region>;
  showSemantic: boolean;
  showLabels: boolean;
  autoRotate: boolean;
  /** X-ray: hide the depth-only shell so deep memories behind it show. */
  xray?: boolean;
  highlightIds: Set<string> | null;
  labels: SceneLabels;
  focusNonce: number;
  resetNonce: number;
  /** Both mode: linked memory + module pair (drives the linked label only). */
  framePair?: [string, string] | null;
  /** Camera preset request from the Views dock menu (nonce changes fire it). */
  preset?: { name: BrainViewPreset; nonce: number } | null;
  /** Turn (radians) or zoom (factor) by a button press; a new nonce fires it. */
  nudge?: { turn: number; zoom: number; nonce: number } | null;
  /** Bump when the Inspector opens/closes: refit the lane, keep orientation. */
  laneNonce?: number;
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

// Lateral ¾ canonical view direction: a front-on camera hides the brain's
// depth and makes the silhouette read as a flat blob; three-quarter framing
// shows frontal volume, temporal/occipital profile and the cerebellum at
// once. The exact distance and target are NOT hardcoded — laneFit() computes
// them for the current panel layout (navigator left, Inspector right, dock
// bottom) so the whole HRA silhouette always sits in the panel-free lane.
const FIT_DIR = new THREE.Vector3(2.75, 0.44, 1.85);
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

/** Scratch candidate collected in updateOverlay (object reused across frames). */
interface OverlayCandidate {
  el: HTMLButtonElement;
  node: GraphNode;
  x: number;
  y: number;
  priority: number;
  forced: boolean;
}

/** Nearby anchor offsets tried for module labels when the home spot collides. */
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

/** Labels kept in the DOM; at most `MAX_FILE_LABELS` of them are visible. */
const MAX_LABEL_ELEMENTS = 96;
const MAX_FILE_LABELS = 24;
/** Full frame rate is kept this long after the last movement or change. */
const ACTIVE_MS = 1200;
/** Ambient web line style: legible connectivity — 1.5 px wide, 0.68 opacity;
 *  dimmed to AMBIENT_LINE_DIMMED while a hover lens is active. */
const AMBIENT_LINE_WIDTH = 1.5;
const AMBIENT_LINE_OPACITY = 0.68;
const AMBIENT_LINE_DIMMED = 0.18;

/** Adaptive quality ladder. The cold-start tier sniffs the GL renderer string
 *  so software rasterization (SwiftShader/llvmpipe) never begins at full cost;
 *  runtime frame measurement drops real GPUs down when they are slow. */
const QUALITY_TIERS: BrainQualityTier[] = ['high', 'medium', 'low', 'low-power'];
const SOFTWARE_GL = /swiftshader|llvmpipe|softpipe|software rasterizer/i;

interface CameraTween {
  start: number;
  dur: number;
  fromPos: THREE.Vector3;
  toPos: THREE.Vector3;
  fromTarget: THREE.Vector3;
  toTarget: THREE.Vector3;
}

/** Preset view directions (unit): Fit keeps the familiar lateral-¾ framing,
 *  the others are clinical orientations (+z is anterior, ±x the hemispheres,
 *  +y superior). */
const PRESET_DIRS: Record<BrainViewPreset, THREE.Vector3> = {
  fit: new THREE.Vector3(2.75, 0.44, 1.85).normalize(),
  'lateral-l': new THREE.Vector3(-1, 0.08, 0.14).normalize(),
  'lateral-r': new THREE.Vector3(1, 0.08, 0.14).normalize(),
  anterior: new THREE.Vector3(0.08, 0.2, 1).normalize(),
  superior: new THREE.Vector3(0, 1, 0.22).normalize(),
};

class BrainEngine {
  private container: HTMLDivElement;
  private cb: { onSelect: (id: string | null) => void; onAutoRotatePause: () => void };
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
  private fastChecks = 0;
  private reducedMotion = false;
  private qualityTier: BrainQualityTier = 'high';
  /** GL_RENDERER string, recorded in the debug state next to FPS. */
  private glRendererString = '';
  /** Bloomless tiers render straight to the canvas (in-shader ACES via the
   *  tonemapping/colorspace chunks) — one full-screen pass fewer, which is
   *  what software rasterizers need. */
  private directRender = false;
  /** Satellite visual scale for the current tier (count always stays 9–12). */
  private satelliteScale = 1;
  private scaffoldStride = 1;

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

  // scene objects — the brain IS the nodes: one point cloud (somas +
  // satellites), the dim atlas scaffold for sparse graphs, LineSegments2 for
  // the ambient web / focus / hover lens, and capped travelling pulses.
  private pointCloud: THREE.Points | null = null;
  private pointGeo: THREE.BufferGeometry | null = null;
  private somaUniforms: SomaUniforms;
  private sizeAttr: THREE.BufferAttribute | null = null;
  private alphaAttr: THREE.BufferAttribute | null = null;
  private colorAttr: THREE.BufferAttribute | null = null;
  private satBaseSizes: Float32Array = new Float32Array(0);
  private scaffoldPoints: THREE.Points | null = null;
  private ambientLines: LineSegments2 | null = null;
  private ambientLineMat: ReturnType<typeof createEdgeLineMaterial> | null = null;
  private ambientPulsePoints: THREE.Points | null = null;
  private ambientPulseUniforms: PulseUniforms | null = null;
  private focusLines: LineSegments2 | null = null;
  private focusLineMat: ReturnType<typeof createEdgeLineMaterial> | null = null;
  private cascadePoints: THREE.Points | null = null;
  private cascadeUniforms: PulseUniforms | null = null;
  private cascadeStart = -1;
  private lensLines: LineSegments2 | null = null;
  private lensLineMat: ReturnType<typeof createEdgeLineMaterial> | null = null;
  private nodeLabels: NodeLabel[] = [];
  /** Selection emphasis: the selected soma redrawn in front of the depth-only
   *  shell (depthTest false, renderOrder 6) so a search-selected deep or
   *  back-hemisphere node is never buried by the occluder. */
  private selectionMarker: THREE.Points | null = null;
  private selectionMarkerGeo: THREE.BufferGeometry | null = null;
  /** P1 depth-only occluder: mid-radius HRA-derived shell (colorWrite:false)
   *  that hides the deep interior + back hemisphere; x-ray turns it off. */
  private occluderMesh: THREE.Mesh | null = null;
  private xray = false;
  /** True while the scene shows the memory brain (no code file nodes). */
  private memoryLayer = false;

  // graph state
  private nodes: GraphNode[] = [];
  private edges: GraphEdge[] = [];
  private atlas = brainAtlas();
  private layout: SomaSatelliteLayout | null = null;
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
  /** True once the first resize armed the lane-fitted intro/home view. */
  private introDone = false;
  /** Debounce handle for the post-resize lane refit. */
  private laneRefitTimer = 0;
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

  // updateOverlay scratch reused across frames (no per-frame allocation).
  // `projectOut` is returned by the local project() helper and is only read
  // by callers before the next project() call, so sharing one object is safe.
  private tmpProjectVec = new THREE.Vector3();
  private projectOut = { x: 0, y: 0, visible: false };
  private trialRect: LabelRect = { x1: 0, y1: 0, x2: 0, y2: 0 };
  private placedRects: LabelRect[] = [];
  private placedRectPool: LabelRect[] = [];
  private reservedRects: LabelRect[] = [];
  private reservedRectPool: LabelRect[] = [];
  private overlayCandidates: OverlayCandidate[] = [];
  private overlayCandidatePool: OverlayCandidate[] = [];

  // debug state (window.__brainDebug)
  private frameTimes = new Float32Array(60);
  private frameTimesCount = 0;
  private state: BrainDebugState;

  constructor(container: HTMLDivElement, cb: { onSelect: (id: string | null) => void; onAutoRotatePause: () => void }) {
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
    // Composer-path fix: RenderPass's explicit clear() uses the GL clear state
    // left by the previous frame's OutputPass (rendered to screen, so the clear
    // color was converted to sRGB) — which would wash the HalfFloat HDR buffer
    // ~10× too bright and double-encode through ACES. A scene background makes
    // WebGLBackground re-set the clear per target (linear for RTs, sRGB for the
    // canvas) and force-clear inside renderer.render, so every tier gets the
    // correct background.
    this.scene.background = new THREE.Color(0x03040c);
    // BRAIN-V2 §4: HDR linear + ACES; the composer's OutputPass applies the
    // renderer tone mapping when it writes to the canvas.
    this.renderer.toneMapping = THREE.ACESFilmicToneMapping;
    this.renderer.info.autoReset = false;
    this.maxPixelRatio = Math.min(1.75, window.devicePixelRatio || 1);
    this.pixelRatio = this.maxPixelRatio;

    // Cold-start quality: software rasterizers never begin at full cost. The
    // masked gl.RENDERER string is useless ("WebKit WebGL"); the unmasked
    // string from WEBGL_debug_renderer_info names the real device.
    let glRenderer = '';
    try {
      const gl = this.renderer.getContext();
      const ext = gl.getExtension('WEBGL_debug_renderer_info');
      glRenderer = String(
        ext
          ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL)
          : gl.getParameter(gl.RENDERER),
      );
    } catch {
      /* renderer string unavailable */
    }
    this.glRendererString = glRenderer;
    const startTier = SOFTWARE_GL.test(glRenderer) ? 'low-power' : 'high';

    this.renderer.setPixelRatio(this.pixelRatio);
    this.renderer.domElement.className = 'brain-canvas';
    this.renderer.domElement.setAttribute('aria-hidden', 'true');
    container.appendChild(this.renderer.domElement);

    this.camera = new THREE.PerspectiveCamera(FOV, 1, 0.1, 80);
    this.camera.position.copy(INTRO_POS);

    this.controls = new OrbitControls(this.camera, this.renderer.domElement);
    this.controls.enableDamping = true;
    this.controls.dampingFactor = 0.07;
    this.controls.enablePan = false;
    this.controls.rotateSpeed = 0.58;
    this.controls.zoomSpeed = 0.75;
    this.controls.minDistance = 1.45;
    this.controls.maxDistance = 9;
    this.controls.autoRotateSpeed = 0.55;
    this.controls.target.set(
      HRA_ENVELOPE.center[0],
      HRA_ENVELOPE.center[1],
      HRA_ENVELOPE.center[2],
    );
    this.controls.update();
    // The intro tween / initial snap is armed by the first resize(), once the
    // mount size (and therefore the panel-safe lane) is known.

    // Overlay: region labels, selected chip, hover tooltip (HTML, no React re-renders).
    this.overlay = document.createElement('div');
    this.overlay.className = 'brain-overlay';
    container.appendChild(this.overlay);

    for (const region of REGIONS) {
      const el = document.createElement('div');
      el.className = 'brain-region-label';
      el.setAttribute('aria-hidden', 'true');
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
    this.selectedChip.setAttribute('aria-hidden', 'true');
    this.selectedChipDot = document.createElement('span');
    this.selectedChipDot.className = 'brain-selected-dot';
    this.selectedChipText = document.createElement('span');
    this.selectedChipText.className = 'brain-selected-text';
    this.selectedChip.append(this.selectedChipDot, this.selectedChipText);
    this.selectedChip.style.display = 'none';
    this.overlay.appendChild(this.selectedChip);

    this.tooltip = document.createElement('div');
    this.tooltip.className = 'brain-tooltip';
    this.tooltip.setAttribute('aria-hidden', 'true');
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

    // Post-processing: HDR linear render → bloom (budget: strength 0.32,
    // radius 0.5, threshold 0.9) → ACES output. Bloom is disabled only by the
    // adaptive low-power tier.
    this.composer = new EffectComposer(this.renderer);
    this.composer.setPixelRatio(this.pixelRatio);
    this.composer.addPass(new RenderPass(this.scene, this.camera));
    this.bloomPass = new UnrealBloomPass(
      new THREE.Vector2(1, 1),
      BLOOM_BUDGET.strength,
      BLOOM_BUDGET.radius,
      BLOOM_BUDGET.threshold,
    );
    this.composer.addPass(this.bloomPass);
    this.composer.addPass(new OutputPass());

    this.somaUniforms = createSomaUniforms(this.pixelRatio, this.reducedMotion ? 0 : 1);

    REGIONS.forEach((r) => this.regionColors.set(r, new THREE.Color(REGION_COLOR[r])));

    // P1 depth-only occluder, built once from the generated CBRD shell. It is
    // opaque (renders in the opaque pass before every transparent point/line)
    // and writes depth only. The shell is mid-radius (0.62× the cloud's
    // support), so its front cap hides the deep interior and the back
    // hemisphere while the surface cloud — front hemisphere and silhouette
    // ring — stays fully visible; x-ray turns it off to reveal deep points.
    const occluder = brainOccluder();
    const occluderGeo = new THREE.BufferGeometry();
    occluderGeo.setAttribute('position', new THREE.BufferAttribute(occluder.positions, 3));
    occluderGeo.setIndex(new THREE.BufferAttribute(occluder.indices, 1));
    const occluderMat = new THREE.MeshBasicMaterial({ colorWrite: false });
    this.occluderMesh = new THREE.Mesh(occluderGeo, occluderMat);
    this.occluderMesh.frustumCulled = false;
    this.occluderMesh.renderOrder = -2;
    this.occluderMesh.visible = false;
    this.scene.add(this.occluderMesh);

    // Selection marker: one point-sprite clone of the selected soma that
    // ignores depth, so the selection is always visible above the shell.
    const markerGeo = new THREE.BufferGeometry();
    markerGeo.setAttribute('position', new THREE.BufferAttribute(new Float32Array(3), 3));
    markerGeo.setAttribute('aSize', new THREE.BufferAttribute(new Float32Array(1), 1));
    markerGeo.setAttribute('aAlpha', new THREE.BufferAttribute(new Float32Array(1), 1));
    markerGeo.setAttribute('aColor', new THREE.BufferAttribute(new Float32Array(3), 3));
    markerGeo.setAttribute('aCore', new THREE.BufferAttribute(new Float32Array([1]), 1));
    markerGeo.setAttribute('aSeed', new THREE.BufferAttribute(new Float32Array([0]), 1));
    const markerMat = createSomaMaterial(this.somaUniforms);
    markerMat.depthTest = false;
    this.selectionMarkerGeo = markerGeo;
    this.selectionMarker = new THREE.Points(markerGeo, markerMat);
    this.selectionMarker.frustumCulled = false;
    this.selectionMarker.renderOrder = 6;
    this.selectionMarker.visible = false;
    this.scene.add(this.selectionMarker);

    this.state = this.freshDebugState();
    installBrainDebug({
      getState: () => ({ ...this.state }),
      getCamera: (): BrainCameraDebug => ({
        position: this.camera.position.toArray() as [number, number, number],
        target: this.controls.target.toArray() as [number, number, number],
        quaternion: this.camera.quaternion.toArray() as [number, number, number, number],
        matrixWorld: this.camera.matrixWorld.toArray(),
        matrixWorldInverse: this.camera.matrixWorldInverse.toArray(),
        projectionMatrix: this.camera.projectionMatrix.toArray(),
        width: this.width,
        height: this.height,
        fov: FOV,
      }),
      getWorldAnchors: () => {
        const out: Record<string, [number, number, number]> = {};
        for (const node of this.nodes) out[node.id] = [node.pos[0], node.pos[1], node.pos[2]];
        return out;
      },
      getDrawnPoints: () => {
        const attr = this.pointGeo?.getAttribute('position') as THREE.BufferAttribute | undefined;
        return attr ? Array.from(attr.array as Float32Array) : [];
      },
      getScaffoldPoints: () => {
        const attr = this.scaffoldPoints?.geometry.getAttribute(
          'position',
        ) as THREE.BufferAttribute | undefined;
        return attr ? Array.from(attr.array as Float32Array) : [];
      },
    });
    this.applyQualityTier(startTier);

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
      // One soma per real item + 9–12 seeded satellites per soma, anchored to
      // atlas gyral slots. Satellites are visual branching, never records.
      this.layout = somaSatelliteLayout(nodes, this.atlas);
      const somaCount = nodes.length;
      const satCount = this.layout.satellites.length / 3;
      const total = somaCount + satCount;

      const positions = new Float32Array(total * 3);
      positions.set(this.layout.soma, 0);
      positions.set(this.layout.satellites, somaCount * 3);

      const sizes = new Float32Array(total);
      const alphas = new Float32Array(total);
      const colors = new Float32Array(total * 3);
      const cores = new Float32Array(total);
      const seeds = new Float32Array(total);
      const satBase = new Float32Array(satCount);

      nodes.forEach((_, i) => {
        seeds[i] = (i * 0.6180339887) % 1;
        cores[i] = 1;
      });
      const ringRand = mulberry32(0x5a7e11e5);
      for (let s = 0; s < satCount; s++) {
        const gi = somaCount + s;
        seeds[gi] = ringRand();
        cores[gi] = 0;
        // 3.2–4.6: micro-points that read as dendritic branching around the
        // soma, never as separate records.
        satBase[s] = 3.2 + ringRand() * 1.4;
      }
      this.satBaseSizes = satBase;

      const geo = new THREE.BufferGeometry();
      this.sizeAttr = new THREE.BufferAttribute(sizes, 1);
      this.alphaAttr = new THREE.BufferAttribute(alphas, 1);
      this.colorAttr = new THREE.BufferAttribute(colors, 3);
      geo.setAttribute('position', new THREE.BufferAttribute(positions, 3));
      geo.setAttribute('aSize', this.sizeAttr);
      geo.setAttribute('aAlpha', this.alphaAttr);
      geo.setAttribute('aColor', this.colorAttr);
      geo.setAttribute('aCore', new THREE.BufferAttribute(cores, 1));
      geo.setAttribute('aSeed', new THREE.BufferAttribute(seeds, 1));
      this.pointGeo = geo;

      const points = new THREE.Points(geo, createSomaMaterial(this.somaUniforms));
      points.frustumCulled = false;
      points.renderOrder = 1;
      this.scene.add(points);
      this.pointCloud = points;

      // Dim anatomical scaffold — ALWAYS on; rebuildScaffold picks the
      // sparse/dense tuning from the visible item count.
      this.rebuildScaffold();
    } else {
      this.layout = null;
    }

    this.state.realItems = nodes.length;
    this.state.somaPoints = nodes.length;
    this.state.satellitePoints = this.layout ? this.layout.satellites.length / 3 : 0;
    this.state.atlasSource = this.atlas.manifest.source;
    this.state.atlasHash = this.atlas.manifest.sha256;
    this.state.layoutVersion = LAYOUT_VERSION;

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
    // One clean 1-hop cascade per selection change (outgoing cyan, incoming
    // pink); the focus lines then stay put. No moving pulses under
    // prefers-reduced-motion — the uniforms gate motion, not the geometry.
    if (id) this.cascadeStart = performance.now();
    this.applyStyle();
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
    this.updateLines();
  }

  setShowLabels(show: boolean): void {
    this.wake();
    this.showLabels = show;
  }

  setAutoRotate(enabled: boolean): void {
    this.autoRotate = enabled;
    this.controls.autoRotate = enabled && !this.tween;
  }

  /** X-ray: hide the depth-only shell so deep memories behind it show. */
  setXray(on: boolean): void {
    if (this.xray === on) return;
    this.xray = on;
    this.updateOccluderVisibility();
    this.wake();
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

  /** Default view: the canonical ¾ direction, distance and target fitted to
   *  the current panel-safe lane (never a hardcoded pose). */
  resetView(): void {
    if (this.disposed) return;
    const { pos, target } = this.laneFit(FIT_DIR.clone().normalize());
    this.startTween(pos, target, this.reducedMotion ? 1 : 850);
  }

  /** Refit the CURRENT view direction to the panel-safe lane: distance and
   *  target offset only — the orientation (and any chosen preset) is
   *  preserved. Runs when the Inspector opens/closes or the canvas resizes,
   *  so the whole HRA silhouette and every DOM label stay between the
   *  navigator and the Inspector. */
  refitLane(dur = 500): void {
    if (this.disposed) return;
    const dir = this.camera.position.clone().sub(this.controls.target);
    if (dir.lengthSq() < 1e-6) dir.copy(FIT_DIR);
    dir.normalize();
    const { pos, target } = this.laneFit(dir);
    this.startTween(pos, target, this.reducedMotion ? 1 : dur);
  }

  /** Fit `dir` so the entire HRA envelope projects inside the panel-safe
   *  rectangle: distance from the ellipsoid support extents, target shifted
   *  so the brain centers in the lane (navigator left, Inspector right,
   *  header top, dock/hint bottom). */
  private laneFit(dir: THREE.Vector3): { pos: THREE.Vector3; target: THREE.Vector3 } {
    this.refreshSafeBounds();
    const w = Math.max(1, this.width);
    const h = Math.max(1, this.height);
    const { center, radii } = HRA_ENVELOPE;
    const camRight = new THREE.Vector3().crossVectors(this.camera.up, dir).normalize();
    const camUp = new THREE.Vector3().crossVectors(dir, camRight).normalize();
    // Support function of the axis-aligned HRA ellipsoid along one unit axis.
    const halfAlong = (u: THREE.Vector3) =>
      Math.hypot(radii[0] * u.x, radii[1] * u.y, radii[2] * u.z);
    const hw = halfAlong(camRight);
    const hh = halfAlong(camUp);
    const tanHalfY = Math.tan((FOV * Math.PI) / 360);
    const tanHalfX = tanHalfY * (w / h);
    const safeW = Math.max(140, this.safe.right - this.safe.left);
    const safeH = Math.max(140, this.safe.bottom - this.safe.top);
    const distance = clamp(
      Math.max((hw * w) / (safeW * tanHalfX), (hh * h) / (safeH * tanHalfY)) * 1.07,
      this.controls.minDistance + 0.3,
      this.controls.maxDistance,
    );
    const s = h / (2 * tanHalfY * distance); // px per world unit at target depth
    const target = new THREE.Vector3(center[0], center[1], center[2])
      .addScaledVector(camRight, -((this.safe.left + this.safe.right) / 2 - w / 2) / s)
      .addScaledVector(camUp, -(h / 2 - (this.safe.top + this.safe.bottom) / 2) / s);
    const pos = target.clone().add(dir.clone().multiplyScalar(distance));
    return { pos, target };
  }

  /** Initial framing, armed by the first resize() once the lane is known. */
  private applyHomeView(): void {
    const { pos, target } = this.laneFit(FIT_DIR.clone().normalize());
    if (this.reducedMotion) {
      this.camera.position.copy(pos);
      this.controls.target.copy(target);
      this.controls.update();
    } else {
      this.startTween(pos, target, 2000);
    }
  }

  /** Debounced lane refit after a canvas resize (skipped mid-tween/drag). */
  private scheduleLaneRefit(): void {
    window.clearTimeout(this.laneRefitTimer);
    this.laneRefitTimer = window.setTimeout(() => {
      if (this.disposed || this.dragging || this.tween || !this.introDone) return;
      this.refitLane(360);
    }, 220);
  }

  /** Named camera preset: the preset's direction, fitted to the lane. */
  applyPreset(name: BrainViewPreset): void {
    if (this.disposed) return;
    const { pos, target } = this.laneFit(PRESET_DIRS[name].clone());
    this.startTween(pos, target, this.reducedMotion ? 1 : 640);
  }

  /** The same turn and zoom as dragging and the wheel, for buttons and keys. */
  nudge(turn: number, zoom: number): void {
    if (this.disposed) return;
    // A second press continues from where the first one is heading.
    const target = (this.tween?.toTarget ?? this.controls.target).clone();
    const from = this.tween?.toPos ?? this.camera.position;
    const offset = from.clone().sub(target).applyAxisAngle(this.camera.up, turn);
    offset.setLength(
      clamp(offset.length() * zoom, this.controls.minDistance, this.controls.maxDistance),
    );
    this.startTween(target.clone().add(offset), target, this.reducedMotion ? 1 : 260);
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    removeBrainDebug();
    cancelAnimationFrame(this.raf);
    window.clearTimeout(this.laneRefitTimer);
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
    this.disposeScaffold();
    if (this.occluderMesh) {
      this.scene.remove(this.occluderMesh);
      this.occluderMesh.geometry.dispose();
      (this.occluderMesh.material as THREE.Material).dispose();
      this.occluderMesh = null;
    }
    if (this.selectionMarker) {
      this.scene.remove(this.selectionMarker);
      this.selectionMarkerGeo?.dispose();
      (this.selectionMarker.material as THREE.Material).dispose();
      this.selectionMarker = null;
      this.selectionMarkerGeo = null;
    }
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

  private freshDebugState(): BrainDebugState {
    return {
      rendererVersion: THREE.REVISION,
      ready: false,
      realItems: 0,
      somaPoints: 0,
      satellitePoints: 0,
      ambientEdges: 0,
      focusEdges: 0,
      ambientPulses: 0,
      focusPulses: 0,
      selectedId: null,
      selectionHop: 0,
      fps: 0,
      frameMs: 0,
      pixelRatio: this.pixelRatio,
      qualityTier: this.qualityTier,
      bloom: { ...BLOOM_BUDGET, enabled: true },
      toneMapping: TONE_MAPPING,
      atlasSource: this.atlas.manifest.source,
      atlasHash: this.atlas.manifest.sha256,
      rendererString: this.glRendererString,
      drawCalls: 0,
      triangles: 0,
      reducedMotion: this.reducedMotion,
      layoutVersion: LAYOUT_VERSION,
      depthOccluderVisible: false,
    };
  }

  /** Apply a quality tier: satellites lose visual weight first, then DPR,
   *  then bloom — geometry (soma count, satellite count) is never cut, so the
   *  "9–12 satellites per soma" invariant holds at every tier. Software
   *  rasterizers (SwiftShader/llvmpipe) also render below DPR 1 and with a
   *  thinned scaffold: fragment cost dominates there, not geometry. */
  private applyQualityTier(tier: BrainQualityTier): void {
    this.qualityTier = tier;
    this.satelliteScale = tier === 'high' ? 1 : tier === 'medium' ? 0.62 : 0.45;
    this.scaffoldStride = tier === 'high' || tier === 'medium' ? 1 : tier === 'low' ? 2 : 4;
    const dprCap =
      tier === 'high'
        ? this.maxPixelRatio
        : tier === 'medium'
          ? this.maxPixelRatio * 0.85
          : tier === 'low'
            ? 1
            : 0.75;
    this.bloomPass.enabled = tier !== 'low-power';
    this.directRender = tier === 'low' || tier === 'low-power';
    this.applyPixelRatio(Math.min(this.maxPixelRatio, dprCap));
    this.state.qualityTier = tier;
    this.state.bloom = { ...BLOOM_BUDGET, enabled: this.bloomPass.enabled };
    this.rebuildScaffold();
    if (this.pointCloud) this.applyNodes();
  }

  private rebuildScaffold(): void {
    this.disposeScaffold();
    const visible = this.visibleFlags.length
      ? this.visibleFlags.filter(Boolean).length
      : this.nodes.length;
    const positions = scaffoldPositions(this.atlas, this.scaffoldStride);
    const count = positions.length / 3;
    // A clearly legible dim brain silhouette: the atlas slots must read as a
    // brain made of points (never a solid membrane) even at the lowest
    // adaptive tiers, so size/alpha/tint stay above the visibility floor.
    // Dense graphs (>= SCAFFOLD_DENSE_ITEMS real items) dim the anatomy
    // further (alpha 0.26, tint 0.55) so the reference form stays visible
    // behind real somas/satellites without competing with them; sparse
    // graphs keep the brighter 0.36/0.67 tuning.
    const dense = visible >= SCAFFOLD_DENSE_ITEMS;
    const sizes = new Float32Array(count).fill(3.4);
    const alphas = new Float32Array(count).fill(dense ? 0.26 : 0.36);
    const cores = new Float32Array(count);
    const seeds = new Float32Array(count);
    const colors = new Float32Array(count * 3);
    const tint = new THREE.Color();
    const tintScale = dense ? 0.55 : 0.67;
    for (let i = 0; i < count; i++) {
      seeds[i] = (i * 0.6180339887) % 1;
      // Atlas region ids index REGIONS in the same order the generator used.
      const regionIndex = this.atlas.regionIds[i * this.scaffoldStride] ?? 0;
      const name = REGIONS[regionIndex] ?? 'prefrontal';
      tint.set(REGION_COLOR[name]).multiplyScalar(tintScale);
      colors[i * 3] = tint.r;
      colors[i * 3 + 1] = tint.g;
      colors[i * 3 + 2] = tint.b;
    }
    const geo = new THREE.BufferGeometry();
    geo.setAttribute('position', new THREE.BufferAttribute(positions, 3));
    geo.setAttribute('aSize', new THREE.BufferAttribute(sizes, 1));
    geo.setAttribute('aAlpha', new THREE.BufferAttribute(alphas, 1));
    geo.setAttribute('aColor', new THREE.BufferAttribute(colors, 3));
    geo.setAttribute('aCore', new THREE.BufferAttribute(cores, 1));
    geo.setAttribute('aSeed', new THREE.BufferAttribute(seeds, 1));
    const points = new THREE.Points(geo, createSomaMaterial(this.somaUniforms));
    points.frustumCulled = false;
    points.renderOrder = -1;
    this.scene.add(points);
    this.scaffoldPoints = points;
  }

  private disposeScaffold(): void {
    if (!this.scaffoldPoints) return;
    this.scene.remove(this.scaffoldPoints);
    this.scaffoldPoints.geometry.dispose();
    (this.scaffoldPoints.material as THREE.Material).dispose();
    this.scaffoldPoints = null;
  }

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
    this.disposeLines();
    if (this.pointCloud) {
      this.scene.remove(this.pointCloud);
      (this.pointCloud.material as THREE.Material).dispose();
      this.pointCloud = null;
    }
    this.pointGeo?.dispose();
    this.pointGeo = null;
    this.sizeAttr = null;
    this.alphaAttr = null;
    this.colorAttr = null;
  }

  private disposeLines(): void {
    const drop = (obj: LineSegments2 | null, mat: THREE.Material | null) => {
      if (obj) {
        this.scene.remove(obj);
        obj.geometry.dispose();
      }
      mat?.dispose();
    };
    drop(this.ambientLines, this.ambientLineMat);
    this.ambientLines = null;
    this.ambientLineMat = null;
    drop(this.focusLines, this.focusLineMat);
    this.focusLines = null;
    this.focusLineMat = null;
    drop(this.lensLines, this.lensLineMat);
    this.lensLines = null;
    this.lensLineMat = null;
    if (this.ambientPulsePoints) {
      this.scene.remove(this.ambientPulsePoints);
      this.ambientPulsePoints.geometry.dispose();
      (this.ambientPulsePoints.material as THREE.Material).dispose();
      this.ambientPulsePoints = null;
    }
    this.ambientPulseUniforms = null;
    if (this.cascadePoints) {
      this.scene.remove(this.cascadePoints);
      this.cascadePoints.geometry.dispose();
      (this.cascadePoints.material as THREE.Material).dispose();
      this.cascadePoints = null;
    }
    this.cascadeUniforms = null;
    this.state.ambientEdges = 0;
    this.state.focusEdges = 0;
    this.state.ambientPulses = 0;
    this.state.focusPulses = 0;
  }

  private isHidden(node: GraphNode): boolean {
    // Indexed code files/modules are filtered by the layer/language controls in
    // BrainMap; the anatomical region toggles only hide memory nodes.
    if (node.layer === 'code' || node.layer === 'module') return false;
    return this.hiddenRegions.has(node.region);
  }

  /** The memory brain is on screen when memory nodes are drawn without code
   *  files. In Both one selected file may stand next to the folder dots; the
   *  brain stays. updateOverlay uses the same condition for region labels. */
  private computeMemoryLayer(): boolean {
    const has = (layer: string) => this.nodes.some((node) => node.layer === layer);
    return (
      this.nodes.some((node) => node.layer !== 'code' && node.layer !== 'module') &&
      (!has('code') || has('module'))
    );
  }

  private updateOccluderVisibility(): void {
    const visible = this.memoryLayer && !this.xray && this.nodes.length > 0;
    if (this.occluderMesh) this.occluderMesh.visible = visible;
    this.state.depthOccluderVisible = visible;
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

  /** Soma sprite size in shader units — fine crisp points, not suns: memory
   *  8–14, code 7–12, module 10–17, with modest importance/degree scaling
   *  (the vertex shader multiplies by uPixelRatio × 4.2/−mv.z). */
  private somaSize(node: GraphNode): number {
    if (node.layer === 'module') return 10 + 7 * this.moduleShare(node);
    if (node.layer === 'code') return 7 + clamp(node.importance, 0, 1) * 5;
    return 8 + clamp(node.importance, 0, 1) * 4.5 + Math.min(node.degree, 10) * 0.15;
  }

  /** Restyle somas + satellites in place: sizes, alphas, colors. Positions are
   *  untouched — filtering never moves anything. */
  private applyNodes(): void {
    const nodes = this.nodes;
    this.visibleFlags = nodes.map((node) => !this.isHidden(node));
    if (!this.sizeAttr || !this.alphaAttr || !this.colorAttr || !this.layout) return;
    const somaCount = nodes.length;

    for (let i = 0; i < nodes.length; i++) {
      const node = nodes[i];
      const hidden = !this.visibleFlags[i];
      const lit = this.isLit(node);
      const selected = node.id === this.selectedId;
      const hovered = node.id === this.hoveredId;
      const regionColor = this.nodeColor(node);

      // Soma
      let size = this.somaSize(node);
      let alpha = 0.66 + 0.3 * clamp(node.importance, 0, 1);
      if (hidden) {
        size = 0;
        alpha = 0;
      } else {
        if (!lit) {
          size *= 0.66;
          alpha *= 0.28;
        }
        if (selected) {
          size *= 1.45;
          alpha = 1;
        } else if (hovered) {
          size *= 1.2;
          alpha = Math.min(1, alpha * 1.25);
        }
      }
      this.sizeAttr.setX(i, size);
      this.alphaAttr.setX(i, alpha);
      this.tmpColor.copy(regionColor);
      if (!lit) this.tmpColor.multiplyScalar(0.3);
      else this.tmpColor.multiplyScalar(0.84 + 0.24 * clamp(node.importance, 0, 1));
      if (selected) this.tmpColor.lerp(this.whiteColor, 0.22);
      this.colorAttr.setXYZ(i, this.tmpColor.r, this.tmpColor.g, this.tmpColor.b);

      // Satellites: visual branching — same state as their soma, always far
      // smaller and dimmer, never pickable.
      const ring = this.layout.rings[i];
      if (!hidden) {
        this.tmpColor.copy(regionColor);
        if (!lit) this.tmpColor.multiplyScalar(0.34);
        else this.tmpColor.multiplyScalar(0.8);
      }
      for (let j = 0; j < ring.count; j++) {
        const gi = somaCount + ring.start + j;
        const base = this.satBaseSizes[ring.start + j] ?? 3;
        if (hidden) {
          this.sizeAttr.setX(gi, 0);
          this.alphaAttr.setX(gi, 0);
        } else {
          const dim = !lit ? 0.35 : selected || hovered ? 1 : 0.78;
          this.sizeAttr.setX(gi, base * this.satelliteScale * (selected ? 1.25 : 1));
          // Effective alpha ≈ 0.56 lit / 0.72 selected / 0.25 unlit: branching
          // that is clearly visible next to its soma.
          this.alphaAttr.setX(gi, 0.72 * dim);
        }
        this.colorAttr.setXYZ(gi, this.tmpColor.r, this.tmpColor.g, this.tmpColor.b);
      }
    }
    this.sizeAttr.needsUpdate = true;
    this.alphaAttr.needsUpdate = true;
    this.colorAttr.needsUpdate = true;
  }

  /** Redraw the depth-ignoring selection marker over the selected soma. */
  private updateSelectionMarker(): void {
    if (!this.selectionMarker || !this.selectionMarkerGeo) return;
    const idx = this.selectedId ? this.nodeIndex.get(this.selectedId) : undefined;
    const node = idx !== undefined ? this.nodes[idx] : undefined;
    const visible = Boolean(node && !this.isHidden(node));
    this.selectionMarker.visible = visible;
    if (!visible || !node) return;
    const pos = this.selectionMarkerGeo.getAttribute('position') as THREE.BufferAttribute;
    pos.setXYZ(0, node.pos[0], node.pos[1], node.pos[2]);
    pos.needsUpdate = true;
    (this.selectionMarkerGeo.getAttribute('aSize') as THREE.BufferAttribute).setX(
      0,
      this.somaSize(node) * 1.5,
    );
    (this.selectionMarkerGeo.getAttribute('aAlpha') as THREE.BufferAttribute).setX(0, 1);
    const color = this.nodeColor(node).clone().lerp(this.whiteColor, 0.3);
    (this.selectionMarkerGeo.getAttribute('aColor') as THREE.BufferAttribute).setXYZ(
      0,
      color.r,
      color.g,
      color.b,
    );
    this.selectionMarkerGeo.getAttribute('aSize').needsUpdate = true;
    this.selectionMarkerGeo.getAttribute('aAlpha').needsUpdate = true;
    this.selectionMarkerGeo.getAttribute('aColor').needsUpdate = true;
  }

  private applyStyle(rebuildLines = true): void {
    if (this.disposed) return;
    this.memoryLayer = this.computeMemoryLayer();
    this.updateOccluderVisibility();
    this.applyNodes();
    this.updateSelectionMarker();
    if (rebuildLines) this.updateLines();
    this.refreshSelectedChip();
    this.refreshTooltip();
  }

  // ---------------------------------------------------------------- lines

  /** Straight LineSegments2 segment payload for one edge with a subtle
   *  brighten-towards-target gradient (direction without arrowheads). */
  private edgeSegment(
    edge: GraphEdge,
    a: GraphNode,
    b: GraphNode,
    pos: number[],
    col: number[],
    brightness = 1,
  ): void {
    pos.push(a.pos[0], a.pos[1], a.pos[2], b.pos[0], b.pos[1], b.pos[2]);
    const base = this.tmpColor
      .set(edge.flow ? (edge.flow === 'out' ? '#38bdf8' : '#f472b6') : relationColor(edge.relation))
      .clone();
    base.multiplyScalar((0.5 + 0.5 * clamp(edge.weight, 0, 1)) * 0.78 * brightness);
    const end = base.clone().multiplyScalar(1.35);
    col.push(base.r, base.g, base.b, end.r, end.g, end.b);
  }

  private buildLineSegments(
    pos: number[],
    col: number[],
    widthPx: number,
    opacity: number,
    renderOrder: number,
  ): { lines: LineSegments2; mat: ReturnType<typeof createEdgeLineMaterial> } {
    const geo = new LineSegmentsGeometry();
    geo.setPositions(new Float32Array(pos));
    geo.setColors(new Float32Array(col));
    const mat = createEdgeLineMaterial(widthPx, opacity);
    mat.resolution.set(this.width, this.height);
    const lines = new LineSegments2(geo, mat);
    lines.frustumCulled = false;
    lines.renderOrder = renderOrder;
    this.scene.add(lines);
    return { lines, mat };
  }

  private disposeLens(): void {
    if (!this.lensLines) return;
    this.scene.remove(this.lensLines);
    this.lensLines.geometry.dispose();
    this.lensLineMat?.dispose();
    this.lensLineMat = null;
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
        this.edgeSegment({ ...edge, flow }, a, b, pos, col, 1.15);
        ids.add(a.id);
        ids.add(b.id);
      }
      if (pos.length > 0) {
        const built = this.buildLineSegments(pos, col, 1.6, 0.92, 2);
        this.lensLines = built.lines;
        this.lensLineMat = built.mat;
        // Hovering a memory only reveals its file link; it never fades the brain.
        if (node.layer === 'module' || node.layer === 'code') this.lensIds = ids;
      }
    }
    const faded = this.lensIds !== null;
    if (this.ambientLineMat) this.ambientLineMat.opacity = faded ? AMBIENT_LINE_DIMMED : AMBIENT_LINE_OPACITY;
    if (this.ambientPulsePoints) this.ambientPulsePoints.visible = !faded;
    if (this.focusLineMat) this.focusLineMat.opacity = faded ? 0.3 : 0.95;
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
    return this.ambientPulsePoints ? 33 : 66;
  }

  /** Rebuild the drawn link layer: ambient web (≤600 + module arcs), focus
   *  edges (≤28), the ≤24-pulse selection cascade and ≤96 ambient pulses. */
  private updateLines(): void {
    this.disposeLines();
    if (this.nodes.length === 0) return;

    const visibleItems = this.visibleFlags.filter(Boolean).length;
    const edgeVisible = (edge: GraphEdge) => {
      const a = this.nodes[this.nodeIndex.get(edge.source) ?? -1];
      const b = this.nodes[this.nodeIndex.get(edge.target) ?? -1];
      return Boolean(a && b && !this.isHidden(a) && !this.isHidden(b));
    };
    const pool = this.edges.filter((e) => edgeVisible(e) && (this.showSemantic || !e.semantic));
    const ambient = ambientWebEdges(pool, visibleItems);

    if (ambient.length > 0) {
      const pos: number[] = [];
      const col: number[] = [];
      for (const edge of ambient) {
        const a = this.nodes[this.nodeIndex.get(edge.source) ?? -1];
        const b = this.nodes[this.nodeIndex.get(edge.target) ?? -1];
        if (!a || !b) continue;
        this.edgeSegment(edge, a, b, pos, col);
      }
      if (pos.length > 0) {
        const built = this.buildLineSegments(
          pos,
          col,
          AMBIENT_LINE_WIDTH,
          AMBIENT_LINE_OPACITY,
          0,
        );
        this.ambientLines = built.lines;
        this.ambientLineMat = built.mat;
      }
    }
    this.state.ambientEdges = ambient.length;

    // Focus edges of the current selection (≤28, 1-hop).
    const focus = focusEdges(pool, this.selectedId);
    if (focus.length > 0) {
      const pos: number[] = [];
      const col: number[] = [];
      for (const edge of focus) {
        const a = this.nodes[this.nodeIndex.get(edge.source) ?? -1];
        const b = this.nodes[this.nodeIndex.get(edge.target) ?? -1];
        if (!a || !b) continue;
        this.edgeSegment(edge, a, b, pos, col, 1.3);
      }
      if (pos.length > 0) {
        const built = this.buildLineSegments(pos, col, 2, 0.95, 2);
        // Focus edges of the selection ignore depth: they must stay visible
        // over the depth-only shell (back-hemisphere selections included).
        built.mat.depthTest = false;
        this.focusLines = built.lines;
        this.focusLineMat = built.mat;
      }
    }
    this.state.focusEdges = focus.length;
    this.state.selectionHop = this.selectedId ? 1 : 0;
    this.state.selectedId = this.selectedId;

    // Ambient traffic: ≤96 looping pulses along the strongest ambient edges.
    const carriers = ambientPulseEdges(ambient);
    if (carriers.length > 0) {
      const count = carriers.length;
      const positions = new Float32Array(count * 3);
      const control = new Float32Array(count * 3);
      const end = new Float32Array(count * 3);
      const colors = new Float32Array(count * 3);
      const phase = new Float32Array(count);
      const speed = new Float32Array(count);
      const size = new Float32Array(count);
      const delay = new Float32Array(count);
      carriers.forEach((edge, i) => {
        const a = this.nodes[this.nodeIndex.get(edge.source) ?? -1];
        const b = this.nodes[this.nodeIndex.get(edge.target) ?? -1];
        if (!a || !b) return;
        positions.set(a.pos, i * 3);
        end.set(b.pos, i * 3);
        const wobble = Math.sin(edge.id * 1.618 + 0.7);
        control[i * 3] = (a.pos[0] + b.pos[0]) * 0.42 + 0.05 * wobble;
        control[i * 3 + 1] = (a.pos[1] + b.pos[1]) * 0.42 + 0.06 * Math.cos(edge.id * 0.77);
        control[i * 3 + 2] = (a.pos[2] + b.pos[2]) * 0.42 + 0.05 * wobble;
        const c = this.tmpColor.set(relationColor(edge.relation)).multiplyScalar(0.9);
        colors.set([c.r, c.g, c.b], i * 3);
        phase[i] = ((edge.id * 0.6180339887) % 1 + 1) % 1;
        speed[i] = 0.09 + 0.13 * clamp(edge.weight, 0, 1);
        size[i] = 7 + 5 * clamp(edge.weight, 0, 1);
      });
      const geo = new THREE.BufferGeometry();
      geo.setAttribute('position', new THREE.BufferAttribute(positions, 3));
      geo.setAttribute('aControl', new THREE.BufferAttribute(control, 3));
      geo.setAttribute('aEnd', new THREE.BufferAttribute(end, 3));
      geo.setAttribute('aColor', new THREE.BufferAttribute(colors, 3));
      geo.setAttribute('aPhase', new THREE.BufferAttribute(phase, 1));
      geo.setAttribute('aSpeed', new THREE.BufferAttribute(speed, 1));
      geo.setAttribute('aSize', new THREE.BufferAttribute(size, 1));
      geo.setAttribute('aDelay', new THREE.BufferAttribute(delay, 1));
      this.ambientPulseUniforms = createPulseUniforms(
        this.pixelRatio,
        this.reducedMotion ? 0 : 1,
        true,
      );
      const points = new THREE.Points(geo, createPulseMaterial(this.ambientPulseUniforms));
      points.frustumCulled = false;
      points.renderOrder = 3;
      this.scene.add(points);
      this.ambientPulsePoints = points;
    }
    this.state.ambientPulses = this.reducedMotion ? 0 : carriers.length;

    // One-shot 1-hop selection cascade: outgoing cyan, incoming pink.
    const cascade = selectionCascade(pool, this.selectedId);
    if (cascade.length > 0) {
      const count = cascade.length;
      const positions = new Float32Array(count * 3);
      const control = new Float32Array(count * 3);
      const end = new Float32Array(count * 3);
      const colors = new Float32Array(count * 3);
      const phase = new Float32Array(count);
      const speed = new Float32Array(count);
      const size = new Float32Array(count);
      const delay = new Float32Array(count);
      cascade.forEach((pulse, i) => {
        const sourceId = pulse.flow === 'out' ? pulse.edge.source : pulse.edge.target;
        const targetId = pulse.flow === 'out' ? pulse.edge.target : pulse.edge.source;
        const a = this.nodes[this.nodeIndex.get(sourceId) ?? -1];
        const b = this.nodes[this.nodeIndex.get(targetId) ?? -1];
        if (!a || !b) return;
        positions.set(a.pos, i * 3);
        end.set(b.pos, i * 3);
        control[i * 3] = (a.pos[0] + b.pos[0]) * 0.5;
        control[i * 3 + 1] = (a.pos[1] + b.pos[1]) * 0.5;
        control[i * 3 + 2] = (a.pos[2] + b.pos[2]) * 0.5;
        const c = this.tmpColor.set(pulse.color).multiplyScalar(1.05);
        colors.set([c.r, c.g, c.b], i * 3);
        speed[i] = 0.85;
        size[i] = 9 + 4 * clamp(pulse.edge.weight, 0, 1);
        delay[i] = i * 0.045;
      });
      const geo = new THREE.BufferGeometry();
      geo.setAttribute('position', new THREE.BufferAttribute(positions, 3));
      geo.setAttribute('aControl', new THREE.BufferAttribute(control, 3));
      geo.setAttribute('aEnd', new THREE.BufferAttribute(end, 3));
      geo.setAttribute('aColor', new THREE.BufferAttribute(colors, 3));
      geo.setAttribute('aPhase', new THREE.BufferAttribute(phase, 1));
      geo.setAttribute('aSpeed', new THREE.BufferAttribute(speed, 1));
      geo.setAttribute('aSize', new THREE.BufferAttribute(size, 1));
      geo.setAttribute('aDelay', new THREE.BufferAttribute(delay, 1));
      this.cascadeUniforms = createPulseUniforms(
        this.pixelRatio,
        this.reducedMotion ? 0 : 1,
        false,
      );
      const points = new THREE.Points(geo, createPulseMaterial(this.cascadeUniforms));
      points.frustumCulled = false;
      points.renderOrder = 4;
      // The selection cascade rides the focus edges: also never buried by the
      // depth-only shell.
      (points.material as THREE.ShaderMaterial).depthTest = false;
      this.scene.add(points);
      this.cascadePoints = points;
    }
    this.state.focusPulses = this.reducedMotion ? 0 : cascade.length;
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
          : `${labels.kindName(node.kind)} · ${formatPercent(node.confidence, document.documentElement.lang)}`;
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
    // memory focus also keeps the module cloud in view so the touches bridge
    // remains visible.
    const hasModules = this.nodes.some((n) => n.layer === 'module');
    const distance =
      node.layer === 'code' || node.layer === 'module' ? 3.05 : hasModules ? 2.9 : 1.85;
    // Aim the focused node at the CENTER of the panel-safe lane (Inspector
    // right, navigator left) so the lens never sits under a panel.
    this.refreshSafeBounds();
    const s = this.height / (2 * Math.tan((FOV * Math.PI) / 360) * distance);
    const camRight = new THREE.Vector3().crossVectors(this.camera.up, dir).normalize();
    target.addScaledVector(
      camRight,
      -((this.safe.left + this.safe.right) / 2 - this.width / 2) / s,
    );
    const toPos = target.clone().add(dir.multiplyScalar(distance));
    this.startTween(toPos, target, this.reducedMotion ? 1 : 720);
  }

  setLinked(id: string | null): void {
    if (this.linkedId === id) return;
    this.linkedId = id;
    this.wake();
  }

  // NOTE: Both-mode pair framing no longer tweens the camera. Panning a pair
  // into the lane pushed the rest of the brain under the left navigator (the
  // "...NTAL" clipped-label defect). The camera is owned by the lane refit
  // (Inspector open/close) + applyPreset + focusNode; the linked module keeps
  // its label priority through setLinked above.

  /** Screen-space picking with a generous 18 px slop: forgiving on desktop
   *  and reliable when nodes overlap in a 3D perspective projection. Only
   *  somas are pickable — satellites are never data records. */
  private pickAt(clientX: number, clientY: number): string | null {
    if (this.nodes.length === 0) return null;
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
    // Fat lines compute their screen-space width from the canvas resolution.
    this.ambientLineMat?.resolution.set(w, h);
    this.focusLineMat?.resolution.set(w, h);
    this.lensLineMat?.resolution.set(w, h);
    this.safeCheckedAt = -1;
    if (!this.introDone) {
      // First sizing: arm the lane-fitted intro/home view.
      this.introDone = true;
      this.applyHomeView();
    } else {
      // Later resizes: refit the current orientation to the new lane.
      this.scheduleLaneRefit();
    }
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
    this.somaUniforms.uPixelRatio.value = pr;
    if (this.ambientPulseUniforms) this.ambientPulseUniforms.uPixelRatio.value = pr;
    if (this.cascadeUniforms) this.cascadeUniforms.uPixelRatio.value = pr;
    this.state.pixelRatio = pr;
  }

  private frame = (nowMs: number): void => {
    if (this.disposed) return;
    this.raf = requestAnimationFrame(this.frame);
    if (document.hidden) return;
    const gap = this.frameGap(nowMs);
    if (gap > 0 && nowMs - this.lastRender < gap - 5) return;
    this.lastRender = nowMs;

    this.renderer.info.reset();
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
      const rect = this.renderer.domElement.getBoundingClientRect();
      const id = this.pickAt(rect.left + this.pointerClient.x, rect.top + this.pointerClient.y);
      this.hoverFromUi = false;
      this.setHovered(id);
      this.renderer.domElement.style.cursor = id ? 'pointer' : 'grab';
    }

    // Shader clocks. Under reduced motion every moving primitive is frozen:
    // uMotion = 0 keeps pulses and twinkle invisible/still.
    this.somaUniforms.uTime.value = this.elapsed;
    if (this.ambientPulseUniforms) this.ambientPulseUniforms.uTime.value = this.elapsed;
    if (this.cascadeUniforms) {
      this.cascadeUniforms.uTime.value = this.elapsed;
      this.cascadeUniforms.uProgress.value =
        this.cascadeStart >= 0 ? (nowMs - this.cascadeStart) / 1000 : 0;
    }

    this.updateOverlay();

    // Composer (HDR buffer → bloom → OutputPass) on the rich tiers; a single
    // direct pass with in-shader ACES on the bloomless tiers.
    if (this.directRender) {
      this.renderer.render(this.scene, this.camera);
    } else {
      this.composer.render(dt);
    }

    // Debug state: renderer counters + rolling 60-frame FPS.
    this.state.drawCalls = this.renderer.info.render.calls;
    this.state.triangles = this.renderer.info.render.triangles;
    this.frameTimes[this.frameTimesCount % 60] = dt * 1000;
    this.frameTimesCount++;
    const filled = Math.min(60, this.frameTimesCount);
    let sum = 0;
    for (let i = 0; i < filled; i++) sum += this.frameTimes[i];
    this.state.frameMs = dt * 1000;
    this.state.fps = filled === 60 ? 1000 / (sum / filled) : 0;
    this.state.ready = true;

    // Adaptive quality: drop satellites' visual weight, then DPR, then bloom
    // when the frame budget is exceeded. Deliberately slow idle frames say
    // nothing about the GPU. Soma/satellite COUNTS are never cut.
    if (gap > 0) return;
    this.frameAccum += dt;
    this.frameCount++;
    // The first two checks are fast (cold start on an unexpectedly slow GPU);
    // afterwards the R16 cadence applies (≈50 frames).
    const checkAt = this.fastChecks < 2 ? 16 : 50;
    if (this.frameCount >= checkAt) {
      const avg = this.frameAccum / this.frameCount;
      this.frameAccum = 0;
      this.frameCount = 0;
      this.fastChecks++;
      const tierIndex = QUALITY_TIERS.indexOf(this.qualityTier);
      if (avg > 0.028 && tierIndex < QUALITY_TIERS.length - 1) {
        this.applyQualityTier(QUALITY_TIERS[tierIndex + 1]);
      }
    }
  };

  /** Reused-rectangle pool: hands out (and appends) the pool rect at the
   *  active array's current length, creating it on first use. */
  private allocRect(active: LabelRect[], pool: LabelRect[]): LabelRect {
    const index = active.length;
    let rect = pool[index];
    if (!rect) {
      rect = { x1: 0, y1: 0, x2: 0, y2: 0 };
      pool[index] = rect;
    }
    active.push(rect);
    return rect;
  }

  /** Append a copy of `src` (usually the trial rect) to the placed list. */
  private pushPlacedRect(src: LabelRect): void {
    const rect = this.allocRect(this.placedRects, this.placedRectPool);
    rect.x1 = src.x1;
    rect.y1 = src.y1;
    rect.x2 = src.x2;
    rect.y2 = src.y2;
  }

  /** DOM writes only when the value actually changes (idle frames are cheap). */
  private setDisplay(el: HTMLElement, display: string): void {
    if (el.style.display !== display) el.style.display = display;
  }

  private setTransform(el: HTMLElement, transform: string): void {
    if (el.style.transform !== transform) el.style.transform = transform;
  }

  private updateOverlay(): void {
    const w = this.width;
    const h = this.height;
    const nowMs = performance.now();
    if (this.safeCheckedAt < 0 || nowMs - this.safeCheckedAt > 250) {
      this.safeCheckedAt = nowMs;
      this.refreshSafeBounds();
    }
    const safe = this.safe;
    const v = this.tmpProjectVec;

    // Returns the shared projectOut scratch: callers read x/y/visible before
    // the next project() call (never retained across calls).
    const project = (pos: [number, number, number] | THREE.Vector3): { x: number; y: number; visible: boolean } => {
      if (Array.isArray(pos)) v.set(pos[0], pos[1], pos[2]);
      else v.copy(pos);
      v.project(this.camera);
      const out = this.projectOut;
      out.x = (v.x * 0.5 + 0.5) * w;
      out.y = (-v.y * 0.5 + 0.5) * h;
      out.visible = v.z > -1 && v.z < 1 && out.x > -30 && out.x < w + 30 && out.y > -20 && out.y < h + 20;
      return out;
    };

    const placed = this.placedRects;
    placed.length = 0;

    // Selected chip
    const selNode = this.selectedId ? this.nodes[this.nodeIndex.get(this.selectedId) ?? -1] : undefined;
    if (selNode && !this.isHidden(selNode)) {
      const p = project(selNode.pos);
      if (p.visible) {
        this.setDisplay(this.selectedChip, 'flex');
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
        this.setTransform(
          this.selectedChip,
          `translate3d(${chipX.toFixed(1)}px, ${chipY.toFixed(1)}px, 0) translate(-50%, -190%)`,
        );
        const chipRect = this.allocRect(placed, this.placedRectPool);
        chipRect.x1 = chipX - cw / 2;
        chipRect.y1 = chipY - ch * 1.9;
        chipRect.x2 = chipX + cw / 2;
        chipRect.y2 = chipY - ch * 0.9;
      } else {
        this.setDisplay(this.selectedChip, 'none');
      }
    } else {
      this.setDisplay(this.selectedChip, 'none');
    }

    // Region names give way to the selected memory and the folder it is about.
    const reserved = this.reservedRects;
    reserved.length = 0;
    for (const r of placed) reserved.push(r);
    const linkedNode = this.linkedId ? this.nodes[this.nodeIndex.get(this.linkedId) ?? -1] : undefined;
    if (linkedNode && this.showLabels) {
      const p = project(linkedNode.pos);
      if (p.visible) {
        const linkedRect = this.allocRect(reserved, this.reservedRectPool);
        linkedRect.x1 = p.x - 90;
        linkedRect.y1 = p.y - 40;
        linkedRect.x2 = p.x + 90;
        linkedRect.y2 = p.y - 10;
      }
    }

    // Region labels belong to the memory brain; around a focused file the few
    // linked memories are satellites, not anatomy.
    const hasMemory = this.memoryLayer;

    for (const region of REGIONS) {
      const el = this.regionEls.get(region);
      if (!el) continue;
      if (!hasMemory || !this.showLabels || this.hiddenRegions.has(region)) {
        this.setDisplay(el, 'none');
        continue;
      }
      const p = project(REGION_ANCHOR[region]);
      if (!p.visible) {
        this.setDisplay(el, 'none');
        continue;
      }
      const half = 18 + (this.labels?.regionNames[region].length ?? 8) * 4.2;
      const rectAt = (x: number, y: number) => {
        const r = this.trialRect;
        r.x1 = x - half;
        r.y1 = y - 32;
        r.x2 = x + half;
        r.y2 = y - 9;
        return r;
      };
      // Region labels obey the same lane rules as node labels: never under a
      // panel (navigator/Inspector/header/dock) — clamp into the safe lane,
      // hide when nothing fits.
      const hitsPanel = (r: LabelRect) =>
        this.avoidRects.some(
          (a) => !(r.x2 < a.x1 || r.x1 > a.x2 || r.y2 < a.y1 || r.y1 > a.y2),
        );
      const bad = (r: LabelRect) =>
        reserved.some(
          (o) => r.x2 > o.x1 && r.x1 < o.x2 && r.y2 > o.y1 && r.y1 < o.y2,
        ) ||
        hitsPanel(r) ||
        r.x1 < 4 ||
        r.x2 > w - 4;
      let lx = p.x;
      let ly = p.y;
      let rect = rectAt(lx, ly);
      if (bad(rect)) {
        lx = clamp(lx, safe.left + half, Math.max(safe.left + half, safe.right - half));
        ly = clamp(ly, safe.top + 36, Math.max(safe.top + 36, safe.bottom + 14));
        rect = rectAt(lx, ly);
        if (bad(rect)) {
          this.setDisplay(el, 'none');
          continue;
        }
      }
      this.setDisplay(el, 'flex');
      this.setTransform(
        el,
        `translate3d(${lx.toFixed(1)}px, ${ly.toFixed(1)}px, 0) translate(-50%, -140%)`,
      );
      this.pushPlacedRect(rect);
    }

    // 2D clickable DOM labels for code/module nodes. Priority-first placement
    // with rectangle collision culling; file labels are capped so a focused
    // folder never becomes a wall of text.
    const candidates = this.overlayCandidates;
    candidates.length = 0;
    let candidateCount = 0;
    for (const label of this.nodeLabels) {
      const node = this.nodes[this.nodeIndex.get(label.id) ?? -1];
      if (
        !node ||
        !this.showLabels ||
        this.isHidden(node) ||
        node.id === this.selectedId ||
        !this.labelLayer.contains(label.el)
      ) {
        this.setDisplay(label.el, 'none');
        continue;
      }
      const p = project(node.pos);
      if (!p.visible || p.x < 6 || p.x > w - 6 || p.y < 8 || p.y > h - 8) {
        this.setDisplay(label.el, 'none');
        continue;
      }
      const hovered = node.id === this.hoveredId;
      const highlighted = Boolean(this.highlightIds?.has(node.id)) || node.id === this.linkedId;
      const inLens = Boolean(this.lensIds?.has(node.id));
      const dim = this.lensIds !== null && !inLens;
      if (label.el.classList.contains('is-dim') !== dim) {
        label.el.classList.toggle('is-dim', dim);
      }
      // Label LOD: the selected node's chip (always drawn, clamped into the
      // safe lane) leads, then search hits, hover, the hover lens, then plain
      // importance ordering (modules before files before memories).
      const priority = highlighted ? 0 : hovered ? 1 : inLens ? 2 : node.layer === 'module' ? 3 : node.layer === 'code' ? 4 : 5;
      let candidate = this.overlayCandidatePool[candidateCount];
      if (!candidate) {
        candidate = { el: label.el, node, x: 0, y: 0, priority: 0, forced: false };
        this.overlayCandidatePool[candidateCount] = candidate;
      }
      candidateCount++;
      candidate.el = label.el;
      candidate.node = node;
      candidate.x = p.x;
      candidate.y = p.y;
      candidate.priority = priority;
      candidate.forced = hovered || highlighted;
      candidates.push(candidate);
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
    const hitsPanel = (r: LabelRect) =>
      this.avoidRects.some((a) => !(r.x2 < a.x1 || r.x1 > a.x2 || r.y2 < a.y1 || r.y1 > a.y2));
    // In the 3D cloud neighbouring folders can project near each other, so try a
    // few nearby anchor offsets (MODULE_OFFSETS). When none is free the label is
    // hidden rather than stacked on another one; hovering the neuron or its
    // list row brings it back.
    let shownFileLabels = 0;
    for (const candidate of candidates) {
      const isModule = candidate.node.layer === 'module';
      if (!isModule && !candidate.forced && shownFileLabels >= MAX_FILE_LABELS) {
        this.setDisplay(candidate.el, 'none');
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
      const bh = isModule ? 26 : 24;
      // Trial rect is shared scratch: copy it into the placed list (via
      // pushPlacedRect) before the next rectAt call overwrites it.
      const rectAt = (dx: number, dy: number) => {
        const x = candidate.x + dx;
        const y = candidate.y + dy;
        const r = this.trialRect;
        r.x1 = x - bw / 2;
        r.y1 = y - 12 - bh;
        r.x2 = x + bw / 2;
        r.y2 = y - 12;
        return r;
      };
      let dx = 0;
      let dy = 0;
      let rect = rectAt(0, 0);
      if (isModule) {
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
          this.setDisplay(candidate.el, 'none');
          continue;
        } else if (bw > safe.right - safe.left + 1) {
          this.setDisplay(candidate.el, 'none');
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
        this.pushPlacedRect(rect);
      } else {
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
            this.setDisplay(candidate.el, 'none');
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
            this.setDisplay(candidate.el, 'none');
            continue;
          }
          dx = nx - candidate.x;
          dy = ny - candidate.y;
          rect = next;
        }
        this.pushPlacedRect(rect);
      }
      this.setDisplay(candidate.el, 'inline-flex');
      this.setTransform(
        candidate.el,
        `translate3d(${(candidate.x + dx).toFixed(1)}px, ${(candidate.y + dy).toFixed(1)}px, 0) translate(-50%, -140%)`,
      );
      if (!isModule) shownFileLabels++;
    }

    // Hover tooltip
    const hoverNode = !this.dragging && !this.hoverFromUi && this.hoveredId ? this.nodes[this.nodeIndex.get(this.hoveredId) ?? -1] : undefined;
    if (hoverNode && hoverNode.id !== this.selectedId) {
      this.setDisplay(this.tooltip, 'block');
      const tw = this.tooltip.offsetWidth || 220;
      const th = this.tooltip.offsetHeight || 64;
      let x = this.pointerClient.x + 18;
      let y = this.pointerClient.y - th - 12;
      if (x + tw > safe.right) x = this.pointerClient.x - tw - 18;
      if (y < safe.top) y = this.pointerClient.y + 20;
      x = clamp(x, safe.left, Math.max(safe.left, safe.right - tw));
      y = clamp(y, safe.top, Math.max(safe.top, safe.bottom - th));
      this.setTransform(this.tooltip, `translate3d(${x.toFixed(1)}px, ${y.toFixed(1)}px, 0)`);
    } else {
      this.setDisplay(this.tooltip, 'none');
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
    engineRef.current?.setXray(props.xray ?? false);
  }, [props.xray]);

  useEffect(() => {
    engineRef.current?.setHighlight(highlightIds);
  }, [highlightIds]);

  useEffect(() => {
    engineRef.current?.setLabels(labels);
  }, [labels]);

  // Inspector open/close (any panel-layout change BrainMap flags): refit the
  // current orientation to the new lane. Declared BEFORE the focus effect so
  // a deliberate focus zoom fired in the same commit wins the tween.
  const firstLane = useRef(true);
  useEffect(() => {
    if (firstLane.current) {
      firstLane.current = false;
      return;
    }
    engineRef.current?.refitLane();
  }, [props.laneNonce]);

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

  // Camera presets from the Views dock menu. The nonce pattern avoids
  // re-firing when BrainMap re-renders with the same preset object.
  const lastPresetNonce = useRef(0);
  useEffect(() => {
    if (!props.preset || props.preset.nonce === lastPresetNonce.current) return;
    lastPresetNonce.current = props.preset.nonce;
    engineRef.current?.applyPreset(props.preset.name);
  }, [props.preset]);

  const lastNudge = useRef(0);
  useEffect(() => {
    if (!props.nudge || props.nudge.nonce === lastNudge.current) return;
    lastNudge.current = props.nudge.nonce;
    engineRef.current?.nudge(props.nudge.turn, props.nudge.zoom);
  }, [props.nudge]);

  // Both: track the linked memory + module pair. The linked module keeps its
  // label priority; the camera is owned by the lane refit (Inspector
  // open/close) — pair framing must never pan the brain under the navigator.
  const framePairKey = framePair ? framePair.join('|') : null;
  useEffect(() => {
    engineRef.current?.setLinked(framePair ? framePair[1] : null);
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
