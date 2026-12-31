// BRAIN-V2 debug hook: a typed, DOM-observable state object exposed as
// `window.__brainDebug.getState()` while the Brain Map is mounted (deleted on
// unmount). Deterministic tests read this — never canvas pixels
// (docs/BRAIN-MAP-V2.md §6 P0 item 5).

export type BrainQualityTier = 'high' | 'medium' | 'low' | 'low-power';

export interface BrainDebugState {
  /** three.js revision, e.g. "187". */
  rendererVersion: string;
  /** True once the engine has a graph and rendered its first frame. */
  ready: boolean;
  /** Real items on screen (one soma each — never satellites). */
  realItems: number;
  somaPoints: number;
  satellitePoints: number;
  /** Drawn ambient web edges (≤600 incl. ≤24 module arcs). */
  ambientEdges: number;
  /** Drawn focus edges of the selection (≤28). */
  focusEdges: number;
  /** Travelling ambient pulses (≤96; 0 under reduced motion). */
  ambientPulses: number;
  /** One-shot selection cascade pulses (≤24; 0 under reduced motion). */
  focusPulses: number;
  selectedId: string | null;
  /** 1 while a selection cascade is armed, else 0. */
  selectionHop: number;
  /** Rolling 60-frame average FPS (0 until 60 frames rendered). */
  fps: number;
  /** Last frame cost in ms. */
  frameMs: number;
  pixelRatio: number;
  qualityTier: BrainQualityTier;
  /** Bloom budget; `enabled: false` once the adaptive tier cuts it. */
  bloom: { strength: number; radius: number; threshold: number; enabled: boolean } | null;
  toneMapping: string;
  atlasSource: string;
  atlasHash: string;
  /** GL_RENDERER string (e.g. the SwiftShader marker on headless CI) so
   *  measured FPS can be interpreted against the right hardware class. */
  rendererString: string;
  drawCalls: number;
  triangles: number;
  reducedMotion: boolean;
  layoutVersion: string;
  /** P1: true while the depth-only shell hides the back hemisphere. */
  depthOccluderVisible: boolean;
}

export type BrainStateGetter = () => BrainDebugState;

/** Camera snapshot for the cross-layer camera-equality invariant (methods on
 *  the debug hook, deliberately NOT state keys, so the documented
 *  `getState()` key contract stays byte-identical). */
export interface BrainCameraDebug {
  position: [number, number, number];
  /** OrbitControls target. */
  target: [number, number, number];
  quaternion: [number, number, number, number];
  /** Column-major 4×4 matrices (three.js toArray order). */
  matrixWorld: number[];
  matrixWorldInverse: number[];
  projectionMatrix: number[];
  width: number;
  height: number;
  fov: number;
}

export interface BrainDebugHook {
  getState: BrainStateGetter;
  /** Live camera pose + matrices (layer-equality assertions). */
  getCamera?: () => BrainCameraDebug;
  /** id → world anchor for every node currently in the scene graph. */
  getWorldAnchors?: () => Record<string, [number, number, number]>;
  /** Flat xyz of every drawn data point (somas + satellites — never the
   *  anatomical scaffold) for HRA-containment assertions. */
  getDrawnPoints?: () => number[];
  /** Flat xyz of the dim anatomical scaffold (atlas slots — never data,
   *  never pickable) so tests can assert the reference anatomy is present
   *  for sparse AND dense graphs and stays excluded from every data
   *  counter. A hook method, deliberately NOT a state key. */
  getScaffoldPoints?: () => number[];
}

declare global {
  interface Window {
    __brainDebug?: BrainDebugHook;
  }
}

/** Install `window.__brainDebug` for the lifetime of one BrainScene mount. */
export function installBrainDebug(hook: BrainDebugHook): void {
  window.__brainDebug = hook;
}

/** Remove the hook (BrainScene unmount) so stale state never leaks. */
export function removeBrainDebug(): void {
  delete window.__brainDebug;
}
