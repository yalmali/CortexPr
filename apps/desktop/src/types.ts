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
  /** Frontend scene hints for the indexed-file layer (absent on memory nodes). */
  layer?: 'memory' | 'code' | 'module';
  color?: string | null;
  lang?: string;
  lines?: number;
  symbols?: number;
  /** Short label shown beside indexed code/module nodes. */
  shortName?: string;
  /** Directory module key (`module:` nodes) or owning module of a file node. */
  moduleKey?: string;
  /** Number of indexed files in a `module:` node. */
  fileCount?: number;
  /** Memories whose `file_path` points at this file or into this module. */
  memoryCount?: number;
}

export interface GraphEdge {
  id: number;
  source: string;
  target: string;
  relation: string;
  weight: number;
  semantic: boolean;
  note: string | null;
  layer?: 'memory' | 'code';
  /** Direction seen from the focused file or folder (code layer only). */
  flow?: 'out' | 'in';
}

export interface CodeGraphFile {
  id: string;
  path: string;
  lang: string;
  lines: number;
  tokens: number;
  symbols: number;
  degree: number;
  pos: [number, number, number];
}

export interface CodeGraphEdge {
  source: string;
  target: string;
  calls: number;
  imports: number;
  weight: number;
  /** The functions called most, and how many there are. */
  names: string[];
  nameCount: number;
}

export interface CodeGraphData {
  files: CodeGraphFile[];
  edges: CodeGraphEdge[];
  totalFiles: number;
  shownFiles: number;
  totalSymbols: number;
  totalEdges: number;
  shownEdges: number;
  rawEdges: number;
}

export interface GraphData {
  nodes: GraphNode[];
  edges: GraphEdge[];
  code?: CodeGraphData;
  // PERF-3 (perf, pending merge): cap accounting when present.
  shown?: number;
  total?: number;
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

export interface SearchHit {
  node: Node;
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
  capture?: boolean;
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
  reviewState: string;
}

export interface ReviewItem {
  node: Node;
  state: string;
  reason: string;
  evidenceKind: string;
  evidenceRef: string;
  capturedAt: number;
  reviewedAt: number | null;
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
  selectionReasons?: ('textMatch' | 'similarity' | 'focusFile' | 'taskFile')[];
  stale?: boolean;
  provenance?: { grade: string };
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
  status: 'complete' | 'incomplete' | 'failed';
  recoveryCheckpointId: string;
  restoredCount: number;
  unchangedCount: number;
  removedCreatedCount: number;
  removedCreatedPaths: string[];
  skippedCount: number;
  errors: string[];
  warnings: string[];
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
  selfTest?: { ok: boolean; tools: number; command: string[]; error: string | null } | null;
  plugin?: {
    installed: boolean;
    version: string;
    sha256: string;
    pluginDir: string;
    entryPath: string;
    manifestPath: string;
    message: string;
  } | null;
}

export type BootState =
  | { status: 'loading' }
  | { status: 'ready'; boot: Boot }
  | { status: 'error'; message: string };

// ---------------------------------------------------------------- Phase 3: settings
export interface SettingItem {
  key: string;
  /** `secret`: the value only says whether there is one. */
  kind: 'bool' | 'int' | 'string' | 'secret';
  category: string;
  label: string;
  description: string;
  value: JsonValue;
  default: JsonValue;
  defaultBool: boolean;
  defaultInt: number;
  minInt: number;
  maxInt: number;
}

// ---------------------------------------------------------------- Phase 3: skills
export interface SkillRecord {
  id: string;
  name: string;
  description: string;
  categoryPath: string;
  categoryManual: boolean;
  tags: string;
  sourcePath: string;
  sourceKind: string;
  scope: string;
  managed: boolean;
  enabled: boolean;
  contentHash: string;
  bodyChars: number;
  bodyTokens: number;
  originPath: string | null;
  useCount: number;
  lastUsedAt: number | null;
  createdAt: number;
  updatedAt: number;
}

export interface SkillHit {
  skill: SkillRecord;
  score: number;
  lexical: number;
  semantic: number;
}

export interface SkillCategoryNode {
  path: string;
  name: string;
  description: string;
  count: number;
  subtreeCount: number;
  children: SkillCategoryNode[];
}

export interface SkillStats {
  total: number;
  enabled: number;
  managed: number;
  hostVisible: number;
  categoryCount: number;
  catalogTokensAll: number;
  catalogTokensManaged: number;
  bodyTokensTotal: number;
}

export interface SkillSyncReport {
  roots: number;
  scannedFiles: number;
  added: number;
  updated: number;
  unchanged: number;
  removed: number;
  skipped: number;
  durationMs: number;
}

export interface SkillMutationReport {
  changed: number;
  skipped: number;
  errors: string[];
  items: string[];
}

export interface SkillLoadResult {
  skill: SkillRecord;
  body: string;
}

// ---------------------------------------------------------------- Phase 3: code brain
export interface CodeIndexReport {
  indexedFiles: number;
  unchangedFiles: number;
  removedFiles: number;
  skippedFiles: number;
  /** The first skipped files, each with the reason in English. */
  skipped?: { path: string; reason: string }[];
  symbols: number;
  edges: number;
  truncated: boolean;
  durationMs: number;
}

export interface CodeIndexStats {
  files: number;
  symbols: number;
  edges: number;
  tokens: number;
  lines: number;
  lastIndexedAt: number | null;
  languages: string[];
}

export interface CodeSymbol {
  id: string;
  filePath: string;
  name: string;
  kind: string;
  parent: string | null;
  startLine: number;
  endLine: number;
  signature: string;
  tokens: number;
  snippetHash: string;
}

export interface CodeHit {
  symbol: CodeSymbol;
  score: number;
  fileSha: string;
  fileTokens: number;
  /** The comment that matched when name, file and signature do not show it. */
  why?: string;
}

export interface CodeBlock {
  id: string;
  filePath: string;
  lang: string;
  name: string;
  kind: string;
  startLine: number;
  endLine: number;
  signature: string;
  body: string;
  fileSha: string;
  fileTokens: number;
}

export interface CodeEditInput {
  id?: string | null;
  file?: string | null;
  startLine?: number | null;
  endLine?: number | null;
  sha?: string | null;
  newText: string;
}

export interface CodeEditReport {
  editedFiles: Array<{ path: string; sha: string; startLine: number; endLine: number }>;
  checkpointId: string | null;
  reindexed: boolean;
  durationMs: number;
}

// ---------------------------------------------------------------- Phase 3: savings
export interface SavingsEvent {
  id: number;
  projectId: string | null;
  category: string;
  label: string;
  counterfactual: string;
  baselineTokens: number;
  usedTokens: number;
  savedTokens: number;
  overheadTokens: number;
  netSavedTokens: number;
  valueDelivered: boolean;
  detail: string;
  createdAt: number;
}

export interface SavingsCategory {
  category: string;
  label: string;
  events: number;
  baselineTokens: number;
  usedTokens: number;
  overheadTokens: number;
  savedTokens: number;
  netSavedTokens: number;
}

export interface ComputedSavings {
  item: string;
  label: string;
  baselineTokens: number;
  activeTokens: number;
  savedTokens: number;
  detail: string;
}

export interface SavingsBucket {
  label: string;
  events: number;
  baselineTokens: number;
  usedTokens: number;
  overheadTokens: number;
  savedTokens: number;
  netSavedTokens: number;
}

export interface SavingsSummary {
  projectId: string;
  enabled: boolean;
  events: number;
  baselineTokens: number;
  usedTokens: number;
  overheadTokens: number;
  savedTokens: number;
  netSavedTokens: number;
  measured: SavingsBucket;
  potential: SavingsBucket;
  observedBilled: SavingsBucket;
  byCategory: SavingsCategory[];
  recent: SavingsEvent[];
  computed: ComputedSavings[];
  estimatorId: string;
  tokenEstimator: string;
  disclaimer: string;
}

// ---------------------------------------------------------------- Phase 3: extensions
export interface ExtensionInfo {
  id: string;
  name: string;
  description: string;
  kind: string;
  sourceUrl: string;
  binary: string;
  installHint: string;
  builtin: boolean;
  enabled: boolean;
  installed: boolean;
  integrated: boolean;
  status: string;
  detail: string;
  mcpEntry: JsonValue | null;
  binaryPath: string | null;
  installCommand: string | null;
  canInstall: boolean;
  canIntegrate: boolean;
  canRemove: boolean;
}

export interface ExtensionActionReport {
  id: string;
  action: string;
  ok: boolean;
  changed: boolean;
  message: string;
  backupPath: string | null;
  output: string | null;
  extension: ExtensionInfo | null;
}

export interface StorageOptimizeReport {
  embeddingsTotal: number;
  embeddingsRequantized: number;
  dbBytesBefore: number;
  dbBytesAfter: number;
  savedBytes: number;
  vacuumed: boolean;
  walTruncated: boolean;
  searchIndexRebuilt: boolean;
}

export interface DiagnosticsExportOutcome {
  path: string;
  fileName: string;
  bytes: number;
  generatedAt: string;
  counters: number;
  errorEvents: number;
}

// ---------------------------------------------------------------- Phase 4: rolling context

export interface RollDecisionInput {
  key?: string;
  text: string;
  supersedes?: string[];
  expectedActive?: string | null;
}

export interface RollDecision {
  id: string;
  key: string | null;
  text: string;
  status: string;
  supersedes: string[];
  supersededBy: string | null;
  actor?: string;
  session?: string;
  task?: string | null;
  createdAt: number;
}

export interface RollStreamSummary {
  stream: string;
  blocks: number;
  tailChunks: number;
  tailTokens: number;
  archivedChunks: number;
  archivedTokens: number;
  compactedSourceTokens: number;
  compactedTokens: number;
  savedTokens: number;
  prefixHash: string;
  rebaseSuggested: boolean;
  updatedAt: number;
  activeDecisions: number;
  supersededDecisions: number;
}

export interface RollAppendReport {
  stream: string;
  appended: number;
  firstSeq: number;
  lastSeq: number;
  redacted: number;
  flagged: number;
  tailChunks: number;
  tailTokens: number;
  maxTailTokens: number;
  compactRecommended: boolean;
}

export interface RollCompactReport {
  stream: string;
  blockSeq: number;
  blockHash: string;
  mode: string;
  chunksCompacted: number;
  coversFrom: number;
  coversTo: number;
  sourceTokens: number;
  summaryTokens: number;
  savedTokens: number;
  blocks: number;
  tailChunks: number;
  tailTokens: number;
  prefixHash: string;
  rebaseSuggested: boolean;
  flagged: number;
  cacheNote: string;
  archiveNote: string;
  decisionsRecorded: number;
  decisions: RollDecision[];
}

export interface RollRenderReport {
  stream: string;
  text: string;
  tokens: number;
  prefixHash: string;
  prefixTokens: number;
  tailTokens: number;
  blocks: number;
  tailChunks: number;
  rebaseSuggested: boolean;
  hashVerified: boolean;
  activeDecisions: number;
}

export interface RollRebaseReport {
  stream: string;
  blockSeq: number;
  blockHash: string;
  blocksMerged: number;
  sourceTokens: number;
  summaryTokens: number;
  prefixHash: string;
  tailChunks: number;
  tailTokens: number;
  cacheInvalidated: boolean;
  flagged: number;
  note: string;
}

export interface RollExpandReport {
  stream: string;
  blockSeq: number;
  coversFrom: number;
  coversTo: number;
  chunks: Array<{ seq: number; kind: string; text: string; tokens: number }>;
  tokens: number;
  note: string;
}

export interface RollResetReport {
  stream: string;
  removedBlocks: number;
  removedChunks: number;
  removedArchived: number;
}
