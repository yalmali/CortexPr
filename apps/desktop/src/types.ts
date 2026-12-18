// Data-transfer shapes mirrored from `cortex-core` / `crates/gui`.
// Every struct in Rust uses `#[serde(rename_all = "camelCase")]`.

export type NodeKind =
  | 'fact'
  | 'decision'
  | 'dead_end'
  | 'file'
  | 'symbol'
  | 'source'
  | 'claim'
  | 'idea'
  | 'task'
  | 'note';

export type Region =
  | 'prefrontal'
  | 'frontal'
  | 'temporal'
  | 'parietal'
  | 'occipital'
  | 'limbic'
  | 'cerebellum';

export type ViewId =
  | 'overview'
  | 'brain'
  | 'context'
  | 'truth'
  | 'checkpoints'
  | 'workspace'
  | 'connect'
  | 'settings';

export type JsonValue =
  | string
  | number
  | boolean
  | null
  | JsonValue[]
  | { [key: string]: JsonValue };

export interface Project {
  id: string;
  name: string;
  rootPath: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface Boot {
  version: string;
  dataDir: string;
  dbBytes: number;
  embeddingModel: string;
  embeddingDim: number;
  projects: Project[];
  mcpToolCount: number;
  mcpToolTokens: number;
}

export interface Node {
  id: string;
  projectId: string;
  kind: NodeKind;
  title: string;
  content: string;
  summary: string | null;
  status: string;
  confidence: number | null;
  sourceUrl: string | null;
  filePath: string | null;
  contentHash: string;
  tags: string[];
  meta: JsonValue;
  importance: number;
  accessCount: number;
  createdAt: number;
  updatedAt: number;
}

export interface Edge {
  id: number;
  projectId: string;
  fromId: string;
  toId: string;
  relation: string;
  weight: number;
  note: string | null;
  createdAt: number;
}

export interface GraphNode {
  id: string;
  kind: NodeKind;
  title: string;
  summary: string;
  status: string;
  confidence: number;
  region: Region;
  pos: [number, number, number];
  importance: number;
  degree: number;
  tags: string[];
  filePath: string | null;
  sourceUrl: string | null;
  createdAt: number;
  updatedAt: number;
  accessCount: number;
}

export interface GraphEdge {
  id: number;
  source: string;
  target: string;
  relation: string;
  weight: number;
  semantic: boolean;
  note: string | null;
}

export interface GraphData {
  nodes: GraphNode[];
  edges: GraphEdge[];
}

export interface NodeLite {
  id: string;
  kind: NodeKind;
  title: string;
  status: string;
  confidence: number;
  region: Region;
  summary: string;
  filePath: string | null;
  sourceUrl: string | null;
  updatedAt: number;
}

export interface LinkView {
  edge: Edge;
  other: NodeLite;
  direction: 'in' | 'out';
}

export interface NodeDetail {
  node: Node;
  links: LinkView[];
  evidenceCount: number;
  contradictionCount: number;
}

export interface SearchLite {
  node: NodeLite;
  score: number;
  lexical: number;
  semantic: number;
}

export interface ProjectStats {
  projectId: string;
  totalNodes: number;
  totalEdges: number;
  byKind: Record<string, number>;
  byStatus: Record<string, number>;
  claimsTotal: number;
  claimsVerified: number;
  contextPacks: number;
  contextTokensServed: number;
  contextTokensNaive: number;
  checkpoints: number;
  verifications: number;
  verificationsFailed: number;
  dbBytes: number;
}

export interface RegionCount {
  region: Region;
  count: number;
}

export interface Overview {
  stats: ProjectStats;
  recent: NodeLite[];
  regions: RegionCount[];
  verifiedRatio: number;
  tokensSaved: number;
}

export interface RememberInput {
  kind: NodeKind;
  title: string;
  content: string;
  summary?: string;
  status?: string;
  confidence?: number;
  sourceUrl?: string;
  filePath?: string;
  tags: string[];
  evidenceIds: string[];
  contradictsIds: string[];
  meta?: JsonValue;
}

export interface SimilarNode {
  id: string;
  title: string;
  kind: NodeKind;
  score: number;
}

export interface RememberOutcome {
  node: Node;
  deduped: boolean;
  redacted: boolean;
  edgesAdded: number;
  similar: SimilarNode[];
}

export interface ContextItem {
  nodeId: string;
  kind: NodeKind;
  title: string;
  status: string;
  confidence: number;
  score: number;
  tokensEst: number;
  snippet: string;
  sourceUrl: string | null;
  filePath: string | null;
}

export interface ContextSection {
  name: string;
  title: string;
  tokensEst: number;
  items: ContextItem[];
}

export interface ContextPack {
  id: string;
  projectId: string;
  task: string;
  budgetTokens: number;
  tokensEst: number;
  naiveTokensEst: number;
  itemsCount: number;
  omittedCount: number;
  text: string;
  sections: ContextSection[];
  createdAt: number;
}

export interface ContextHistoryItem {
  id: string;
  task: string;
  budgetTokens: number;
  tokensEst: number;
  naiveTokensEst: number;
  itemsCount: number;
  createdAt: number;
}

export interface CheckpointInfo {
  id: string;
  projectId: string;
  label: string;
  kind: string;
  createdAt: number;
  fileCount: number;
  byteCount: number;
  meta: Record<string, unknown> | null;
}

export interface RollbackOutcome {
  checkpointId: string;
  recoveryCheckpointId: string;
  restoredCount: number;
  unchangedCount: number;
  removedCreatedCount: number;
  removedCreatedPaths: string[];
  skippedCount: number;
  errors: string[];
}

export interface Verification {
  id: string;
  projectId: string;
  checkpointId: string | null;
  name: string;
  command: string | null;
  result: 'pass' | 'fail' | 'error' | string;
  notes: string | null;
  autoReverted: boolean;
  rollbackSummary: string | null;
  createdAt: number;
}

export interface HygieneIssue {
  path: string;
  kind: 'junk' | 'secret' | 'untracked' | 'sensitive_file' | string;
  severity: 'high' | 'medium' | 'low' | string;
  detail: string;
  cleanable: boolean;
}

export interface HygieneReport {
  projectId: string;
  root: string;
  scannedFiles: number;
  issues: HygieneIssue[];
  junkCount: number;
  secretCount: number;
  untrackedCount: number;
  cleanableCount: number;
  truncated: boolean;
  scannedAt: number;
}

export interface CleanOutcome {
  removedCount: number;
  removed: string[];
  failed: string[];
}

export interface IntegrationInfo {
  target: string;
  name: string;
  detected: boolean;
  configPath: string;
  configExists: boolean;
  configured: boolean;
  skillPath: string | null;
  skillInstalled: boolean;
  canApply: boolean;
  instructions: string;
  snippet: string;
  preview: string | null;
  applyHint: string | null;
}

export interface IntegrationPreview {
  target: string;
  configPath: string;
  configExists: boolean;
  alreadyConfigured: boolean;
  skillPath: string | null;
  skillInstalled: boolean;
  snippet: string;
  diffSummary: string[];
  resultingConfig: string | null;
  diffPreview: string | null;
  backupWillBeCreated: boolean;
}

export interface ApplyOutcome {
  target: string;
  applied: boolean;
  configPath: string;
  backupPath: string | null;
  skillPath: string | null;
  message: string;
  changed: boolean;
  diffSummary: string[];
}

export type BootState =
  | { status: 'loading' }
  | { status: 'ready'; boot: Boot }
  | { status: 'error'; message: string };
