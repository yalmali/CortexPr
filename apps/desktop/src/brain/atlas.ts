// BRAIN-V2: decoder for the generated CBRN brain atlas
// (src/brain/brain-atlas.generated.ts) and the CBRD depth-only occluder
// (src/brain/brain-occluder.generated.ts). Pure: base64 → typed arrays,
// cached.
//
// Atlas binary layout (little endian):
//   [0..4)   magic 'CBRN'
//   [4]      version (1)
//   [5]      regionCount (7)
//   [6..8)   pointCount u16
//   [8..10)  scale u16 (world units per int16 LSB)
//   then regionCount × { regionId u8, start u16, count u16 }
//   then pointCount × 3 × int16 quantized coordinates
//   then pointCount × u8 region ids (index into the region table order)
//
// Occluder binary layout (little endian):
//   [0..4) magic 'CBRD', [4] version, [5] reserved, [6..8) vertexCount u16,
//   [8..10) faceCount u16, [10..12) scale u16, then int16 xyz vertices,
//   then u16 triangle indices.

import { BRAIN_ATLAS_BASE64, BRAIN_ATLAS_MANIFEST } from './brain-atlas.generated';
import { BRAIN_OCCLUDER_BASE64, BRAIN_OCCLUDER_MANIFEST } from './brain-occluder.generated';

export interface AtlasBucket {
  regionId: number;
  start: number;
  count: number;
}

export interface BrainAtlas {
  /** Dequantized world-space positions, xyz per slot. */
  positions: Float32Array;
  /** Region table index per slot. */
  regionIds: Uint8Array;
  buckets: AtlasBucket[];
  manifest: typeof BRAIN_ATLAS_MANIFEST;
}

function base64ToBytes(text: string): Uint8Array {
  // atob exists in every browser we support and in Node ≥ 16 (tests, scripts).
  const binary = atob(text);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}

let cached: BrainAtlas | null = null;

/** Decode (once) and return the brain atlas. Deterministic and allocation-free
 *  after the first call. */
export function brainAtlas(): BrainAtlas {
  if (cached) return cached;
  const bytes = base64ToBytes(BRAIN_ATLAS_BASE64);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (
    bytes[0] !== 0x43 ||
    bytes[1] !== 0x42 ||
    bytes[2] !== 0x52 ||
    bytes[3] !== 0x4e
  ) {
    throw new Error('brain atlas: bad CBRN magic');
  }
  const version = bytes[4];
  if (version !== 1) throw new Error(`brain atlas: unsupported version ${version}`);
  const regionCount = bytes[5];
  const pointCount = view.getUint16(6, true);
  const scale = view.getUint16(8, true);
  const tableEnd = 10 + regionCount * 5;
  const buckets: AtlasBucket[] = [];
  for (let r = 0; r < regionCount; r++) {
    const o = 10 + r * 5;
    buckets.push({
      regionId: bytes[o],
      start: view.getUint16(o + 1, true),
      count: view.getUint16(o + 3, true),
    });
  }
  const coordsStart = tableEnd;
  const idsStart = coordsStart + pointCount * 6;
  if (idsStart + pointCount !== bytes.length) {
    throw new Error('brain atlas: size mismatch');
  }
  const positions = new Float32Array(pointCount * 3);
  for (let i = 0; i < pointCount * 3; i++) {
    positions[i] = view.getInt16(coordsStart + i * 2, true) / scale;
  }
  const regionIds = bytes.slice(idsStart, idsStart + pointCount);
  cached = { positions, regionIds, buckets, manifest: BRAIN_ATLAS_MANIFEST };
  return cached;
}

export interface BrainOccluder {
  /** Dequantized shell vertices, xyz. */
  positions: Float32Array;
  /** Triangle indices (3 per face). */
  indices: Uint16Array;
  manifest: typeof BRAIN_OCCLUDER_MANIFEST;
}

let occluderCached: BrainOccluder | null = null;

/** Decode (once) the depth-only occluder shell. */
export function brainOccluder(): BrainOccluder {
  if (occluderCached) return occluderCached;
  const bytes = base64ToBytes(BRAIN_OCCLUDER_BASE64);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (bytes[0] !== 0x43 || bytes[1] !== 0x42 || bytes[2] !== 0x52 || bytes[3] !== 0x44) {
    throw new Error('brain occluder: bad CBRD magic');
  }
  if (bytes[4] !== 1) throw new Error(`brain occluder: unsupported version ${bytes[4]}`);
  const vertexCount = view.getUint16(6, true);
  const faceCount = view.getUint16(8, true);
  const scale = view.getUint16(10, true);
  const positions = new Float32Array(vertexCount * 3);
  for (let i = 0; i < vertexCount * 3; i++) {
    positions[i] = view.getInt16(12 + i * 2, true) / scale;
  }
  const idxStart = 12 + vertexCount * 6;
  const indices = new Uint16Array(faceCount * 3);
  for (let i = 0; i < faceCount * 3; i++) {
    indices[i] = view.getUint16(idxStart + i * 2, true);
  }
  if (idxStart + faceCount * 6 !== bytes.length) throw new Error('brain occluder: size mismatch');
  occluderCached = { positions, indices, manifest: BRAIN_OCCLUDER_MANIFEST };
  return occluderCached;
}
