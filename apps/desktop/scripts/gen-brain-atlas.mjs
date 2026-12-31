#!/usr/bin/env node
// BRAIN-V2 atlas generator, offline and deterministic. No network access at
// run time; the source GLB is a local file.
//
// Default mode — real HRA/NIH mesh sampling: parses the NIH 3D / HRA "3D
// Reference Organ for Brain, Male v1.3" glTF binary (3DPX-020960, CC BY 4.0,
// 283 labeled Allen-derived substructures), normalizes it into the Cortex
// brain envelope, samples 16,384 surface points area-weighted with a fixed
// seed, buckets them into the 7 UI region slots (substructure name mapping
// with a nearest-region fallback for unnamed/white-matter/brainstem parts),
// and emits `src/brain/brain-atlas.generated.ts` (CBRN binary + manifest).
//
// `--fallback` mode — procedural fallback atlas seeded on the same HRA/NIH
// region anchors (the region ellipsoids of cortex-core `brain_position`),
// for environments where the GLB is not available. The manifest labels the
// difference honestly; never present fallback data as mesh-derived.
//
// Usage:
//   node apps/desktop/scripts/gen-brain-atlas.mjs [path-to-glb] [--fallback]
// Default GLB path: /tmp/opencode/hra-brain-v1.3.glb

import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const OUT_PATH = resolve(
  dirname(fileURLToPath(import.meta.url)),
  '../src/brain/brain-atlas.generated.ts',
);
const DEFAULT_GLB = '/tmp/opencode/hra-brain-v1.3.glb';
const GLB_SHA256 = '2b9ad5b53e40e9f0936da74f7be38d2eed15604e26358c3870a0ea13499b9a35';
const GLB_BYTES = 11_977_312;

const POINT_COUNT = 16_384;
const SCALE = 8_192; // world units per int16 LSB: 1/8192 ≈ 0.000122
const CLAMP = { x: 1.05, yMin: -0.92, yMax: 0.96, z: 1.08 }; // api.rs clamps
/** Per-axis target box: the union hull of the cortex-core region ellipsoids,
 *  so mesh-sampled anchors live in the same volume as every node. */
const ENVELOPE = { x: 0.72, yMin: -0.72, yMax: 0.64, z: 0.86 };

const REGIONS = ['prefrontal', 'frontal', 'temporal', 'parietal', 'occipital', 'limbic', 'cerebellum'];

// Region ellipsoids — verbatim from crates/core/src/api.rs `brain_position`
// (anchor ax,ay,az + spreads sx,sy,sz), mirrored ±x. Used by the fallback
// generator and as the nearest-region fallback for mesh parts whose names do
// not map to a lobe (white matter, brainstem, ventricles, optic system…).
const REGION_ELLIPSOIDS = REGIONS.map((id) => ({
  id,
  anchor: {
    prefrontal: [0.26, 0.38, 0.66],
    frontal: [0.55, 0.28, 0.42],
    temporal: [0.55, -0.1, 0.08],
    parietal: [0.5, 0.46, -0.26],
    occipital: [0.3, 0.16, -0.7],
    limbic: [0.2, -0.02, 0.0],
    cerebellum: [0.22, -0.58, -0.62],
  }[id],
  spread: {
    prefrontal: [0.17, 0.15, 0.15],
    frontal: [0.14, 0.17, 0.17],
    temporal: [0.13, 0.17, 0.25],
    parietal: [0.15, 0.15, 0.21],
    occipital: [0.15, 0.19, 0.14],
    limbic: [0.1, 0.13, 0.19],
    cerebellum: [0.15, 0.11, 0.15],
  }[id],
}));

// Substructure-name → UI region. First matching rule wins; unmatched parts
// fall back to nearest region ellipsoid per sampled point. Rules follow the
// Allen/HRA structure names in the GLB node list (gyri, nuclei, tracts).
const REGION_RULES = [
  ['cerebellum', /cerebellum|vermis/],
  ['occipital', /occipital|cuneus|lingual|calcarine/],
  ['temporal', /temporal|planum|fusiform/],
  ['parietal', /parietal|postcentral|precuneus|supramarginal|angular/],
  ['frontal', /precentral|paracentral|rolandic/], // primary motor / premotor
  ['limbic', /cingulate|parahippocampal|hippocamp|amygdala|fornix|mammillary|olfactory|septal|subcallosal|piriform|hypothalamus|thalamus|pineal|habenul|collicul|red_nucleus|substantia_nigra|putamen|pallidum|caudate|accumbens|optic|basal_forebrain/],
  ['prefrontal', /frontal|orbital|rectus|opercul|triangular|pole/],
];

function regionForName(name) {
  const n = name.toLowerCase();
  for (const [region, re] of REGION_RULES) if (re.test(n)) return region;
  return null;
}

function nearestRegion(x, y, z) {
  const side = x >= 0 ? 1 : -1;
  let best = null;
  let bestD = Infinity;
  for (const r of REGION_ELLIPSOIDS) {
    const [ax, ay, az] = r.anchor;
    const [sx, sy, sz] = r.spread;
    const d = Math.hypot((x - ax * side) / sx, (y - ay) / sy, (z - az) / sz);
    if (d < bestD) {
      bestD = d;
      best = r.id;
    }
  }
  return best;
}

/** Deterministic PRNG (mulberry32) — same family as the frontend uses. */
function mulberry32(seed) {
  let a = seed >>> 0;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const quantize = (v, lim) =>
  Math.max(-32767, Math.min(32767, Math.round(Math.max(-lim, Math.min(lim, v)) * SCALE)));

// ---------------------------------------------------------------------------
// GLB parsing (glTF 2.0 binary, Node built-ins only)
// ---------------------------------------------------------------------------

function parseGlb(buffer) {
  const dv = new DataView(buffer.buffer, buffer.byteOffset, buffer.byteLength);
  if (dv.getUint32(0, true) !== 0x46546c67) throw new Error('not a glTF binary');
  if (dv.getUint32(4, true) !== 2) throw new Error('unsupported glTF version');
  let off = 12;
  let json = null;
  let binStart = -1;
  while (off < buffer.length) {
    const len = dv.getUint32(off, true);
    const type = dv.getUint32(off + 4, true);
    if (type === 0x4e4f534a) json = JSON.parse(buffer.slice(off + 8, off + 8 + len).toString('utf8'));
    else if (type === 0x004e4942) binStart = off + 8;
    off += 8 + len;
  }
  if (!json || binStart < 0) throw new Error('GLB missing JSON or BIN chunk');
  return { json, binStart, dv };
}

/** Read one accessor as a typed array (positions VEC3 float, indices scalar). */
function readAccessor(glb, index) {
  const a = glb.json.accessors[index];
  const bv = glb.json.bufferViews[a.bufferView];
  const base = glb.binStart + (bv.byteOffset || 0) + (a.byteOffset || 0);
  const stride = bv.byteStride || 0;
  if (a.componentType === 5126 && a.type === 'VEC3') {
    const out = new Float32Array(a.count * 3);
    for (let i = 0; i < a.count; i++) {
      const o = base + i * (stride || 12);
      out[i * 3] = glb.dv.getFloat32(o, true);
      out[i * 3 + 1] = glb.dv.getFloat32(o + 4, true);
      out[i * 3 + 2] = glb.dv.getFloat32(o + 8, true);
    }
    return out;
  }
  if (a.type === 'SCALAR' && (a.componentType === 5123 || a.componentType === 5125)) {
    const bytes = a.componentType === 5123 ? 2 : 4;
    const out = new Uint32Array(a.count);
    for (let i = 0; i < a.count; i++) {
      const o = base + i * (stride || bytes);
      out[i] = a.componentType === 5123 ? glb.dv.getUint16(o, true) : glb.dv.getUint32(o, true);
    }
    return out;
  }
  throw new Error(`unsupported accessor ${a.componentType}/${a.type}`);
}

/** All triangles of every labeled substructure, in raw GLB coordinates, plus
 *  the true GLB totals (before any degenerate-triangle filtering). */
function collectTriangles(glb) {
  const parts = [];
  let min = [Infinity, Infinity, Infinity];
  let max = [-Infinity, -Infinity, -Infinity];
  let totalTriangles = 0;
  let totalVertices = 0;
  for (const node of glb.json.nodes) {
    if (node.mesh === undefined) continue;
    const mesh = glb.json.meshes[node.mesh];
    const region = regionForName(node.name || '');
    for (const prim of mesh.primitives) {
      const pos = readAccessor(glb, prim.attributes.POSITION);
      const idx = readAccessor(glb, prim.indices);
      totalTriangles += idx.length / 3;
      totalVertices += pos.length / 3;
      for (let i = 0; i < pos.length; i += 3) {
        for (let k = 0; k < 3; k++) {
          if (pos[i + k] < min[k]) min[k] = pos[i + k];
          if (pos[i + k] > max[k]) max[k] = pos[i + k];
        }
      }
      parts.push({ name: node.name || '', region, pos, idx });
    }
  }
  return { parts, min, max, totalTriangles, totalVertices };
}

/** Per-axis affine normalization into the Cortex brain envelope (glTF is
 *  already Y-up with +Z anterior — verified on the HRA v1.3 organ). */
function normalizerFor(min, max) {
  const cx = (min[0] + max[0]) / 2;
  const cy = (min[1] + max[1]) / 2;
  const cz = (min[2] + max[2]) / 2;
  const sx = (2 * ENVELOPE.x) / Math.max(1e-9, max[0] - min[0]);
  const sy = (ENVELOPE.yMax - ENVELOPE.yMin) / Math.max(1e-9, max[1] - min[1]);
  const sz = (2 * ENVELOPE.z) / Math.max(1e-9, max[2] - min[2]);
  const yMid = (ENVELOPE.yMax + ENVELOPE.yMin) / 2;
  const margin = 0.97;
  return ([x, y, z]) => [
    (x - cx) * sx * margin,
    yMid + (y - cy) * sy * margin,
    (z - cz) * sz * margin,
  ];
}

// ---------------------------------------------------------------------------
// Area-weighted deterministic surface sampling
// ---------------------------------------------------------------------------

function sampleMeshAtlas(parts, normalize) {
  // Build the global area CMF across every substructure triangle.
  const tris = [];
  let total = 0;
  for (const part of parts) {
    const { pos, idx } = part;
    for (let i = 0; i + 2 < idx.length; i += 3) {
      const a = normalize([pos[idx[i] * 3], pos[idx[i] * 3 + 1], pos[idx[i] * 3 + 2]]);
      const b = normalize([pos[idx[i + 1] * 3], pos[idx[i + 1] * 3 + 1], pos[idx[i + 1] * 3 + 2]]);
      const c = normalize([pos[idx[i + 2] * 3], pos[idx[i + 2] * 3 + 1], pos[idx[i + 2] * 3 + 2]]);
      const area = 0.5 * Math.hypot(
        (b[1] - a[1]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[1] - a[1]),
        (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]),
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]),
      );
      if (!(area > 0)) continue; // degenerate triangles are not sampled
      total += area;
      tris.push({ a, b, c, area, region: part.region, name: part.name });
    }
  }
  const cmf = new Float64Array(tris.length);
  let acc = 0;
  for (let i = 0; i < tris.length; i++) {
    acc += tris[i].area;
    cmf[i] = acc;
  }

  const rand = mulberry32(0x42524e33); // 'CBRN3'
  const points = [];
  for (let n = 0; n < POINT_COUNT; n++) {
    const target = rand() * total;
    // Binary search the CMF.
    let lo = 0;
    let hi = cmf.length - 1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (cmf[mid] < target) lo = mid + 1;
      else hi = mid;
    }
    const t = tris[lo];
    let r1 = rand();
    let r2 = rand();
    if (r1 + r2 > 1) {
      r1 = 1 - r1;
      r2 = 1 - r2;
    }
    const x = t.a[0] + r1 * (t.b[0] - t.a[0]) + r2 * (t.c[0] - t.a[0]);
    const y = t.a[1] + r1 * (t.b[1] - t.a[1]) + r2 * (t.c[1] - t.a[1]);
    const z = t.a[2] + r1 * (t.b[2] - t.a[2]) + r2 * (t.c[2] - t.a[2]);
    const region = t.region ?? nearestRegion(x, y, z);
    points.push({ x, y, z, region });
  }
  return { points, nondegenerateTriangles: tris.length, surfaceArea: total };
}

// ---------------------------------------------------------------------------
// Bucketing + CBRN binary (identical layout in both modes)
// ---------------------------------------------------------------------------

function buildCbrn(points) {
  const buckets = [];
  let cursor = 0;
  const coords = new Int16Array(POINT_COUNT * 3);
  const regionIds = new Uint8Array(POINT_COUNT);
  REGIONS.forEach((region, regionIndex) => {
    const start = cursor;
    for (const p of points) {
      if (p.region !== region) continue;
      coords[cursor * 3] = quantize(p.x, CLAMP.x);
      coords[cursor * 3 + 1] = quantize(p.y, p.y < 0 ? -CLAMP.yMin : CLAMP.yMax);
      coords[cursor * 3 + 2] = quantize(p.z, CLAMP.z);
      regionIds[cursor] = regionIndex;
      cursor++;
    }
    buckets.push({ regionId: regionIndex, start, count: cursor - start });
  });
  if (cursor !== POINT_COUNT) throw new Error(`bucket overflow: ${cursor}`);
  for (const b of buckets) {
    if (b.count < 64) throw new Error(`region bucket ${REGIONS[b.regionId]} too small: ${b.count}`);
  }

  const binary = new Uint8Array(10 + REGIONS.length * 5 + POINT_COUNT * 7);
  const dv = new DataView(binary.buffer);
  binary.set([0x43, 0x42, 0x52, 0x4e], 0); // 'CBRN'
  dv.setUint8(4, 1); // version
  dv.setUint8(5, REGIONS.length);
  dv.setUint16(6, POINT_COUNT, true);
  dv.setUint16(8, SCALE, true);
  let table = 10;
  for (const b of buckets) {
    dv.setUint8(table, b.regionId);
    dv.setUint16(table + 1, b.start, true);
    dv.setUint16(table + 3, b.count, true);
    table += 5;
  }
  binary.set(new Uint8Array(coords.buffer, coords.byteOffset, coords.byteLength), table);
  binary.set(regionIds, table + POINT_COUNT * 6);
  return { binary, buckets };
}

// ---------------------------------------------------------------------------
// Procedural fallback mode (region-ellipsoid sampling, like brain_position)
// ---------------------------------------------------------------------------

function proceduralPoints() {
  const volumes = REGION_ELLIPSOIDS.map((r) => {
    const [sx, sy, sz] = r.spread;
    return (4 / 3) * Math.PI * sx * sy * sz * 2;
  });
  const total = volumes.reduce((s, v) => s + v, 0);
  const exact = volumes.map((v) => (POINT_COUNT * v) / total);
  const counts = exact.map(Math.floor);
  let remainder = POINT_COUNT - counts.reduce((s, v) => s + v, 0);
  const fr = exact.map((v, i) => ({ i, f: v - Math.floor(v) })).sort((a, b) => b.f - a.f);
  for (let k = 0; k < remainder; k++) counts[fr[k % fr.length].i]++;
  const points = [];
  REGION_ELLIPSOIDS.forEach((r, i) => {
    const rand = mulberry32(0x42524e33 ^ (i * 0x9e3779b1));
    const [ax, ay, az] = r.anchor;
    const [sx, sy, sz] = r.spread;
    for (let j = 0; j < counts[i]; j++) {
      const side = rand() < 0.5 ? -1 : 1;
      const u = rand();
      const theta = rand() * Math.PI * 2;
      const phiCos = rand() * 2 - 1;
      const phiSin = Math.sqrt(Math.max(0, 1 - phiCos * phiCos));
      const rad = Math.cbrt(u) * 0.92;
      points.push({
        x: ax * side + phiSin * Math.cos(theta) * rad * sx,
        y: ay + phiSin * Math.sin(theta) * rad * sy,
        z: az + phiCos * rad * sz,
        region: r.id,
      });
    }
  });
  return points;
}

// ---------------------------------------------------------------------------
// Emit the TypeScript module
// ---------------------------------------------------------------------------

const ATTRIBUTION =
  'Kristen Browne; Heidi Schlehlein. 2023. 3D Reference Organ for Brain, Male v1.3. https://doi.org/10.48539/HBM929.XKCL.339. Accessed on December 15, 2023.';

async function emit({ binary, buckets, manifest }) {
  const base64 = Buffer.from(binary).toString('base64');
  const lines = [];
  for (let i = 0; i < base64.length; i += 112) {
    lines.push(`  '${base64.slice(i, i + 112)}'`);
  }
  const ts = `// AUTO-GENERATED by apps/desktop/scripts/gen-brain-atlas.mjs — do not edit.
// Regenerate with: node apps/desktop/scripts/gen-brain-atlas.mjs [glb] [--fallback]
//
// ${manifest.sourceNote}
// Attribution (CC BY 4.0): ${ATTRIBUTION}
// NIH 3D entry: https://3d.nih.gov/entries/3DPX-020960
// License chain: Allen \u2192 HRA v1.3 (CC BY 4.0) \u2192 Cortex.

export const BRAIN_ATLAS_MANIFEST = ${JSON.stringify(manifest, null, 2)} as const;

export const BRAIN_ATLAS_BASE64 = [
${lines.join(' +\n')}
].join('');
`;
  await mkdir(dirname(OUT_PATH), { recursive: true });
  await writeFile(OUT_PATH, ts, 'utf8');
  console.log(`CBRN atlas written: ${OUT_PATH}`);
  console.log(`  mode=${manifest.source} bytes=${binary.length} points=${POINT_COUNT} sha256=${manifest.sha256.slice(0, 16)}…`);
  console.log(`  buckets: ${buckets.map((b, i) => `${REGIONS[i]}=${b.count}`).join(' ')}`);
}

// ---------------------------------------------------------------------------
// Depth-only occluder (P1): icosphere shrink-wrap of the sampled anchor
// cloud. For each icosphere direction the support radius (max extent of the
// cloud along that direction, +2% padding) gives a star-shaped, watertight,
// coarse shell that contains every anchor — rendered with colorWrite:false it
// hides the back hemisphere; x-ray turns it off to reveal deep points.
// ---------------------------------------------------------------------------

const OCCLUDER_SUBDIV = 3;
/** Shell radius as a fraction of the cloud's support radius. A mid-radius
 *  shell hides the deep interior and the back hemisphere behind its front
 *  cap, while the silhouette ring and the front surface of the point cloud
 *  stay visible — the brain remains "made of nodes", never a solid blob. A
 *  full-support shell would occlude every anchor inside it and collapse the
 *  view to a few outliers. */
const OCCLUDER_SHELL_FACTOR = 0.62;

function icosphere(subdiv) {
  const t = (1 + Math.sqrt(5)) / 2;
  let verts = [
    [-1, t, 0], [1, t, 0], [-1, -t, 0], [1, -t, 0],
    [0, -1, t], [0, 1, t], [0, -1, -t], [0, 1, -t],
    [t, 0, -1], [t, 0, 1], [-t, 0, -1], [-t, 0, 1],
  ].map((v) => {
    const l = Math.hypot(...v);
    return [v[0] / l, v[1] / l, v[2] / l];
  });
  let faces = [
    [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11],
    [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
    [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9],
    [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
  ];
  for (let s = 0; s < subdiv; s++) {
    const next = [];
    const cache = new Map();
    const mid = (a, b) => {
      const key = a < b ? `${a}:${b}` : `${b}:${a}`;
      let m = cache.get(key);
      if (m !== undefined) return m;
      const v = [verts[a][0] + verts[b][0], verts[a][1] + verts[b][1], verts[a][2] + verts[b][2]];
      const l = Math.hypot(...v);
      verts.push([v[0] / l, v[1] / l, v[2] / l]);
      m = verts.length - 1;
      cache.set(key, m);
      return m;
    };
    for (const [a, b, c] of faces) {
      const ab = mid(a, b);
      const bc = mid(b, c);
      const ca = mid(c, a);
      next.push([a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]);
    }
    faces = next;
  }
  return { verts, faces };
}

function buildOccluder(points) {
  const cx = points.reduce((s, p) => s + p.x, 0) / points.length;
  const cy = points.reduce((s, p) => s + p.y, 0) / points.length;
  const cz = points.reduce((s, p) => s + p.z, 0) / points.length;
  const { verts, faces } = icosphere(OCCLUDER_SUBDIV);
  const radius = verts.map((d) => {
    let support = 0;
    for (const p of points) {
      const ext = (p.x - cx) * d[0] + (p.y - cy) * d[1] + (p.z - cz) * d[2];
      if (ext > support) support = ext;
    }
    // Mid-radius shell: surface anchors stay outside it (visible), the deep
    // interior sits behind its front cap (hidden until x-ray).
    return support * OCCLUDER_SHELL_FACTOR + 0.01;
  });
  const vertices = new Int16Array(verts.length * 3);
  verts.forEach((d, i) => {
    vertices[i * 3] = quantize(cx + d[0] * radius[i], CLAMP.x);
    vertices[i * 3 + 1] = quantize(cy + d[1] * radius[i], cy + d[1] * radius[i] < 0 ? -CLAMP.yMin : CLAMP.yMax);
    vertices[i * 3 + 2] = quantize(cz + d[2] * radius[i], CLAMP.z);
  });
  const indices = new Uint16Array(faces.length * 3);
  faces.forEach((f, i) => indices.set(f, i * 3));
  const binary = new Uint8Array(12 + vertices.byteLength + indices.byteLength);
  const dv = new DataView(binary.buffer);
  binary.set([0x43, 0x42, 0x52, 0x44], 0); // 'CBRD'
  dv.setUint8(4, 1);
  dv.setUint8(5, 0); // reserved
  dv.setUint16(6, verts.length, true);
  dv.setUint16(8, faces.length, true);
  dv.setUint16(10, SCALE, true);
  binary.set(new Uint8Array(vertices.buffer, vertices.byteOffset, vertices.byteLength), 12);
  binary.set(
    new Uint8Array(indices.buffer, indices.byteOffset, indices.byteLength),
    12 + vertices.byteLength,
  );
  return { binary, vertexCount: verts.length, faceCount: faces.length };
}

async function emitOccluder(binary, meta) {
  const path = resolve(dirname(OUT_PATH), 'brain-occluder.generated.ts');
  const base64 = Buffer.from(binary).toString('base64');
  const lines = [];
  for (let i = 0; i < base64.length; i += 112) {
    lines.push(`  '${base64.slice(i, i + 112)}'`);
  }
  const ts = `// AUTO-GENERATED by apps/desktop/scripts/gen-brain-atlas.mjs — do not edit.
// Depth-only occluder (P1): mid-radius icosphere support shell of the BRAIN-V2
// anchor cloud (0.62× the support radius). Rendered with colorWrite:false it
// hides the deep interior and the back hemisphere; the surface point cloud
// (front hemisphere + silhouette ring) stays visible; x-ray turns it off.
// ${meta.note}
// Attribution (CC BY 4.0): ${ATTRIBUTION}

export const BRAIN_OCCLUDER_MANIFEST = ${JSON.stringify(meta.manifest, null, 2)} as const;

export const BRAIN_OCCLUDER_BASE64 = [
${lines.join(' +\n')}
].join('');
`;
  await mkdir(dirname(path), { recursive: true });
  await writeFile(path, ts, 'utf8');
  console.log(`CBRD occluder written: ${path}`);
  console.log(`  bytes=${binary.length} verts=${meta.vertexCount} faces=${meta.faceCount}`);
}

function occluderMeta(source, atlasSha256) {
  return {
    format: 'CBRD-1',
    derivedFrom: source,
    derivedFromAtlasSha256: atlasSha256,
    method: 'icosphere-support-shell:0.62',
    note:
      'Derivative of the same HRA/NIH v1.3 surface sampling as the anchor atlas: a mid-radius (0.62× support) icosphere shell computed from the sampled cloud — deep interior + back hemisphere occlude, the surface point cloud stays visible. Not the original HRA mesh.',
    license: 'CC BY 4.0',
    licenseUrl: 'https://creativecommons.org/licenses/by/4.0/',
    attribution: ATTRIBUTION,
    licenseChain: 'Allen \u2192 HRA v1.3 \u2192 Cortex',
    modificationNotice:
      'Derivative work: mid-radius icosphere support shell (0.62×) computed offline from the quantized anchor slots; not an extracted HRA mesh.',
    noEndorsement:
      'The licensor does not endorse this use or Cortex (CC BY 4.0 \u00a73(a)(1)(A)).',
    generatedAt: new Date().toISOString().slice(0, 10),
    generator: 'apps/desktop/scripts/gen-brain-atlas.mjs',
  };
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

const args = process.argv.slice(2);
const fallback = args.includes('--fallback');
const glbPath = args.find((a) => !a.startsWith('--')) ?? DEFAULT_GLB;

if (fallback) {
  const points = proceduralPoints();
  const { binary, buckets } = buildCbrn(points);
  const sha256 = createHash('sha256').update(binary).digest('hex');
  const occluder = buildOccluder(points);
  await emitOccluder(occluder.binary, {
    vertexCount: occluder.vertexCount,
    faceCount: occluder.faceCount,
    note: 'Derived from the procedural fallback anchor cloud (no mesh data).',
    manifest: occluderMeta('procedural-fallback-atlas:hra-nih-region-anchors', sha256),
  });
  await emit({
    binary,
    buckets,
    manifest: {
      format: 'CBRN-1',
      source: 'procedural-fallback-atlas:hra-nih-region-anchors',
      sourceNote:
        'Procedural fallback atlas seeded on HRA/NIH region anchors; the HRA/NIH GLB was not sampled, no mesh-derived data.',
      sourceEntry: 'https://3d.nih.gov/entries/3DPX-020960',
      sourceModel: '3D Reference Organ for Brain, Male v1.3 (3DPX-020960)',
      sha256,
      bytes: binary.length,
      points: POINT_COUNT,
      scale: SCALE,
      regions: 7,
      license: 'CC BY 4.0',
      licenseUrl: 'https://creativecommons.org/licenses/by/4.0/',
      attribution: ATTRIBUTION,
      licenseChain: 'Allen \u2192 HRA v1.3 \u2192 Cortex',
      modificationNotice:
        'Adapted conceptually: quantized procedural samples of the published HRA/NIH brain region geometry (region ellipsoids mirrored across hemispheres), not extracted mesh vertices.',
      noEndorsement:
        'The licensor does not endorse this use or Cortex (CC BY 4.0 \u00a73(a)(1)(A)); attribution to Kristen Browne; Heidi Schlehlein / NIH 3D / HRA is required.',
      generatedAt: new Date().toISOString().slice(0, 10),
      generator: 'apps/desktop/scripts/gen-brain-atlas.mjs --fallback',
    },
  });
  process.exit(0);
}

const glbBuffer = await readFile(glbPath).catch(() => {
  console.error(`GLB not found at ${glbPath}. Fetch it once (CC BY 4.0) from NIH 3D 3DPX-020960, or pass --fallback for the honest procedural atlas.`);
  process.exit(1);
});
const glbSha = createHash('sha256').update(glbBuffer).digest('hex');
if (glbSha !== GLB_SHA256) {
  console.error(`GLB sha256 mismatch: expected ${GLB_SHA256}, got ${glbSha}`);
  process.exit(1);
}

const glb = parseGlb(glbBuffer);
const { parts, min, max, totalTriangles, totalVertices } = collectTriangles(glb);
const normalize = normalizerFor(min, max);
const { points, nondegenerateTriangles, surfaceArea } = sampleMeshAtlas(parts, normalize);
const { binary, buckets } = buildCbrn(points);
const sha256 = createHash('sha256').update(binary).digest('hex');

const occluder = buildOccluder(points);
await emitOccluder(occluder.binary, {
  vertexCount: occluder.vertexCount,
  faceCount: occluder.faceCount,
  note: 'Derived from the HRA/NIH v1.3 surface-sampled anchor cloud.',
  manifest: occluderMeta('nih-3d:3DPX-020960:2104502', sha256),
});

await emit({
  binary,
  buckets,
  manifest: {
    format: 'CBRN-1',
    source: 'nih-3d:3DPX-020960:2104502',
    sourceNote:
      'Derivative of the HRA/NIH 3D Reference Organ for Brain, Male v1.3: its 283 labeled substructure meshes were surface-sampled offline (area-weighted, deterministic) and normalized into the Cortex brain envelope.',
    sourceEntry: 'https://3d.nih.gov/entries/3DPX-020960',
    sourceFile: 'https://3d.nih.gov/api/files/2104502',
    sourceModel: '3D Reference Organ for Brain, Male v1.3 (3DPX-020960)',
    sourceSha256: GLB_SHA256,
    sourceBytes: glbBuffer.length,
    sourceTotalTriangles: totalTriangles,
    sourceTotalVertices: totalVertices,
    sampledNondegenerateTriangles: nondegenerateTriangles,
    sourceStructures: parts.length,
    sampledSurfaceArea: Number(surfaceArea.toFixed(3)),
    sha256,
    bytes: binary.length,
    points: POINT_COUNT,
    scale: SCALE,
    regions: 7,
    license: 'CC BY 4.0',
    licenseUrl: 'https://creativecommons.org/licenses/by/4.0/',
    attribution: ATTRIBUTION,
    licenseChain: 'Allen \u2192 HRA v1.3 \u2192 Cortex',
    modificationNotice:
      'Derivative work: quantized anchor slots sampled from the surfaces of the HRA v1.3 brain substructures, per-axis normalized into the Cortex brain envelope and bucketed into 7 UI regions by structure name (nearest-region fallback for white matter, brainstem and unnamed parts). Not the original mesh.',
    noEndorsement:
      'The licensor does not endorse this use or Cortex (CC BY 4.0 \u00a73(a)(1)(A)); attribution to Kristen Browne; Heidi Schlehlein / NIH 3D / HRA is required.',
    generatedAt: new Date().toISOString().slice(0, 10),
    generator: 'apps/desktop/scripts/gen-brain-atlas.mjs',
  },
});
