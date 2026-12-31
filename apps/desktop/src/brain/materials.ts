// BRAIN-V2 pure materials: GLSL point-sprite shaders for somas + satellites
// (one draw call, NormalBlending — no additive whiteout; spec §4 "cap additive
// brightness") and for travelling pulses. Dim anatomical scaffold reuses the
// soma material with tiny sizes/alphas.
//
// Rendering budget from spec §4 / §7: HDR linear + ACES via the composer's
// OutputPass; bloom threshold 0.9, strength 0.32, radius 0.5. Soma cores are
// allowed a *capped* HDR boost (≤1.35) so only they kiss the bloom threshold;
// satellites stay below it.

import * as THREE from 'three';
import { LineMaterial } from 'three/examples/jsm/lines/LineMaterial.js';

export const BLOOM_BUDGET = { strength: 0.32, radius: 0.5, threshold: 0.9 } as const;
export const TONE_MAPPING = 'ACESFilmic';

// ---------------------------------------------------------------------------
// Somas + satellites (single THREE.Points, aCore separates the two kinds)
// ---------------------------------------------------------------------------

export const SOMA_VERT = /* glsl */ `
  uniform float uTime;
  uniform float uPixelRatio;
  uniform float uMotion;
  attribute float aSize;
  attribute float aAlpha;
  attribute float aSeed;
  attribute float aCore;
  attribute vec3 aColor;
  varying vec3 vColor;
  varying float vAlpha;
  varying float vCore;
  void main() {
    vec4 mv = modelViewMatrix * vec4(position, 1.0);
    gl_Position = projectionMatrix * mv;
    // Gentle life in the cloud; frozen (uMotion = 0) under reduced motion.
    float twinkle = 1.0 + uMotion * 0.12 * sin(uTime * 1.35 + aSeed * 39.0);
    gl_PointSize = aSize * uPixelRatio * twinkle * (4.2 / max(0.6, -mv.z));
    gl_PointSize = max(gl_PointSize, 0.0);
    vColor = aColor;
    vAlpha = aAlpha;
    vCore = aCore;
  }
`;

export const SOMA_FRAG = /* glsl */ `
  varying vec3 vColor;
  varying float vAlpha;
  varying float vCore;
  void main() {
    vec2 uv = gl_PointCoord - 0.5;
    float d = length(uv);
    if (d > 0.5) discard;
    float falloff = 1.0 - smoothstep(0.06, 0.5, d);
    float core = (1.0 - smoothstep(0.0, 0.2, d)) * vCore;
    // Capped HDR: a small core boost and a 1.08 cap mean only near-white
    // points kiss the 0.9 bloom threshold — somas stay fine crisp points,
    // never glowing suns. NormalBlending, no additive stacking.
    vec3 col = vColor * (0.82 + falloff * 0.5) + vec3(core * 0.12);
    col = min(col, vec3(1.08));
    gl_FragColor = vec4(col, falloff * vAlpha);
    // When the composer renders this into its HDR buffer these chunks compile
    // to no-ops (tone mapping happens in OutputPass); when the bloomless
    // quality tiers render straight to the canvas they apply ACES + sRGB.
    #include <tonemapping_fragment>
    #include <colorspace_fragment>
  }
`;

export interface SomaUniforms extends Record<string, THREE.IUniform> {
  uTime: { value: number };
  uPixelRatio: { value: number };
  uMotion: { value: number };
}

export function createSomaUniforms(pixelRatio: number, motion: number): SomaUniforms {
  return {
    uTime: { value: 0 },
    uPixelRatio: { value: pixelRatio },
    uMotion: { value: motion },
  };
}

/** Soma/satellite point material. NormalBlending, never additive. */
export function createSomaMaterial(uniforms: SomaUniforms): THREE.ShaderMaterial {
  return new THREE.ShaderMaterial({
    vertexShader: SOMA_VERT,
    fragmentShader: SOMA_FRAG,
    uniforms,
    transparent: true,
    depthWrite: false,
    blending: THREE.NormalBlending,
  });
}

// ---------------------------------------------------------------------------
// Pulses (ambient traffic + one-shot selection cascade on the same shader)
// ---------------------------------------------------------------------------

export const PULSE_VERT = /* glsl */ `
  uniform float uTime;
  uniform float uPixelRatio;
  uniform float uProgress;
  uniform float uLoop;
  uniform float uMotion;
  attribute vec3 aControl;
  attribute vec3 aEnd;
  attribute vec3 aColor;
  attribute float aPhase;
  attribute float aSpeed;
  attribute float aSize;
  attribute float aDelay;
  varying vec3 vColor;
  varying float vAlpha;
  void main() {
    // Ambient pulses loop forever; the selection cascade is one clean wave:
    // each pulse departs after its stagger and is gone when it lands.
    float t;
    if (uLoop > 0.5) {
      t = fract(aPhase + uTime * aSpeed);
    } else {
      t = clamp((uProgress - aDelay) * aSpeed, -1.0, 2.0);
    }
    float u = 1.0 - t;
    vec3 p = u * u * position + 2.0 * u * t * aControl + t * t * aEnd;
    vec4 mv = modelViewMatrix * vec4(p, 1.0);
    gl_Position = projectionMatrix * mv;
    float edgeFade = smoothstep(0.0, 0.12, t) * (1.0 - smoothstep(0.86, 1.0, t));
    float visible = uLoop > 0.5 ? 1.0 : (t >= 0.0 && t <= 1.0 ? 1.0 : 0.0);
    float life = visible * edgeFade * uMotion;
    gl_PointSize = max(aSize * uPixelRatio * life * (5.0 / max(0.6, -mv.z)), 0.0);
    vColor = aColor;
    vAlpha = life;
  }
`;

export const PULSE_FRAG = /* glsl */ `
  varying vec3 vColor;
  varying float vAlpha;
  void main() {
    vec2 uv = gl_PointCoord - 0.5;
    float d = length(uv);
    if (d > 0.5) discard;
    float a = smoothstep(0.5, 0.0, d);
    vec3 col = min(vColor + vec3(0.16), vec3(1.2));
    gl_FragColor = vec4(col, a * a * vAlpha);
    #include <tonemapping_fragment>
    #include <colorspace_fragment>
  }
`;

export interface PulseUniforms extends Record<string, THREE.IUniform> {
  uTime: { value: number };
  uPixelRatio: { value: number };
  uProgress: { value: number };
  uLoop: { value: number };
  uMotion: { value: number };
}

export function createPulseUniforms(pixelRatio: number, motion: number, loop: boolean): PulseUniforms {
  return {
    uTime: { value: 0 },
    uPixelRatio: { value: pixelRatio },
    uProgress: { value: 0 },
    uLoop: { value: loop ? 1 : 0 },
    uMotion: { value: motion },
  };
}

/** Travelling pulse material. Additive but tightly capped (≤96 + ≤24 sprites). */
export function createPulseMaterial(uniforms: PulseUniforms): THREE.ShaderMaterial {
  return new THREE.ShaderMaterial({
    vertexShader: PULSE_VERT,
    fragmentShader: PULSE_FRAG,
    uniforms,
    transparent: true,
    depthWrite: false,
    blending: THREE.AdditiveBlending,
  });
}

// ---------------------------------------------------------------------------
// Ambient web lines (LineSegments2 + LineMaterial, screen-space width)
// ---------------------------------------------------------------------------

/** Line material for the ambient web / focus / hover-lens edges. `resolution`
 *  must be updated by the renderer on every resize (CSS pixels) — three only
 *  refreshes it inside raycast(), never in the render loop. `worldUnits: false`
 *  is mandatory: the r187 default is `true`, which makes `linewidth` a world
 *  unit instead of a screen pixel. */
export function createEdgeLineMaterial(widthPx: number, opacity: number): LineMaterial {
  return new LineMaterial({
    color: 0xffffff,
    vertexColors: true,
    worldUnits: false,
    linewidth: widthPx,
    transparent: true,
    opacity,
    depthWrite: false,
    resolution: new THREE.Vector2(1, 1),
  });
}
