export type DocumentStatus =
  | "PENDING"
  | "PROCESSING"
  | "PARSED"
  | "CHUNKED"
  | "INDEXED"
  | "FAILED";

export interface CollectionSummary {
  collection_id: string;
  total_docs: number;
  indexed_docs: number;
  processing_docs: number;
}

export interface DocumentsSummary {
  total: number;
  indexed: number;
  processing: number;
  failed: number;
}

export interface DocumentListItem {
  doc_id: string;
  collection_id: string;
  source_filename: string;
  status: DocumentStatus;
  chunk_count: number | null;
  file_size_bytes: number;
  created_at: string;
  error_message: string | null;
}

export interface ListDocumentsResponse {
  summary: DocumentsSummary;
  documents: DocumentListItem[];
}

export interface IngestResponse {
  job_id?: string;
  doc_id: string;
  collection_id: string;
  sha256: string;
  status: DocumentStatus;
  artifact_path?: string;
}

export interface JobStatusView {
  job_id: string;
  doc_id: string;
  sha256: string;
  status: DocumentStatus;
  artifact_path: string | null;
  chunk_count?: number | null;
  error_reason: string | null;
  created_at: string;
  updated_at: string;
}

export interface ChunkRecord {
  chunk_id: string;
  doc_id: string;
  chunk_index: number;
  content: string;
  token_count: number;
  page_numbers: number[];
  section_path: string[];
  element_types: string[];
}

export interface ChunkedDocument {
  doc_id: string;
  source_filename: string;
  chunk_count: number;
  chunks: ChunkRecord[];
}

export interface RetrievedChunk {
  chunk_id: string;
  doc_id: string;
  source_filename: string;
  section_path: string[];
  page_numbers: number[];
  rrf_score: number;
  rerank_score: number | null;
  content: string;
}

export interface RetrieveResponse {
  query: string;
  latency_ms: number;
  reranked: boolean;
  results: RetrievedChunk[];
}

export interface SourceCitation {
  id: number;
  chunk_id: string;
  doc_id: string;
  source_filename: string;
  section_path: string[];
  page_numbers: number[];
  rerank_score: number | null;
  content: string;
}

export interface ChatHistoryMessage {
  role: "user" | "assistant";
  content: string;
}

export interface GenerateDoneEvent {
  used_citations: number[];
  hallucinated_citations: number[];
  retrieval_ms: number;
  generation_ms: number;
  refused: boolean;
}

export interface AttachedFileChip {
  localId: string;
  filename: string;
  sizeBytes: number;
  docId?: string;
  jobId?: string;
  status: DocumentStatus | "UPLOADING";
  error?: string;
}

export interface DashboardRuntime {
  active_workers: number;
  max_workers: number;
  queued_jobs: number;
  queue_capacity: number;
  max_chunk_tokens: number;
  chunk_overlap_tokens: number;
  uptime_secs: number;
}

export interface DashboardCounts {
  total_documents: number;
  pending: number;
  processing: number;
  parsed: number;
  chunked: number;
  indexed: number;
  failed: number;
  total_chunks: number;
}

export interface RecentJobItem {
  job_id: string;
  doc_id: string;
  source_filename: string;
  sha256: string;
  status: DocumentStatus;
  chunk_count: number | null;
  error_reason: string | null;
  duration_ms: number;
  created_at: string;
  updated_at: string;
}

export interface DashboardSnapshot {
  runtime: DashboardRuntime;
  counts: DashboardCounts;
  recent_jobs: RecentJobItem[];
}

function cleanBase(baseUrl: string): string {
  return baseUrl.trim().replace(/\/+$/, "") || "http://localhost:8080";
}

export async function checkHealth(baseUrl: string): Promise<boolean> {
  try {
    const res = await fetch(`${cleanBase(baseUrl)}/health`);
    return res.ok;
  } catch {
    return false;
  }
}

export async function listCollections(baseUrl: string): Promise<CollectionSummary[]> {
  const res = await fetch(`${cleanBase(baseUrl)}/v1/collections`);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  const data = await res.json();
  return data.collections ?? [];
}

export async function listDocuments(
  baseUrl: string,
  collectionId?: string,
  status?: string
): Promise<ListDocumentsResponse> {
  const params = new URLSearchParams();
  if (collectionId) params.set("collection_id", collectionId);
  if (status) params.set("status", status);
  const qs = params.toString() ? `?${params.toString()}` : "";
  const res = await fetch(`${cleanBase(baseUrl)}/v1/documents${qs}`);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json();
}

export async function ingestDocument(
  baseUrl: string,
  file: File,
  collectionId: string
): Promise<{ status: number; data: IngestResponse }> {
  const form = new FormData();
  form.append("collection_id", collectionId);
  form.append("file", file);

  const res = await fetch(`${cleanBase(baseUrl)}/v1/ingest`, {
    method: "POST",
    body: form,
  });
  const data = await res.json();
  if (!res.ok) {
    throw new Error(data.error || `Upload failed (HTTP ${res.status})`);
  }
  return { status: res.status, data };
}

export async function getJobStatus(baseUrl: string, jobId: string): Promise<JobStatusView> {
  const res = await fetch(`${cleanBase(baseUrl)}/v1/jobs/${jobId}`);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json();
}

export async function getDocumentChunks(baseUrl: string, docId: string): Promise<ChunkedDocument> {
  const res = await fetch(`${cleanBase(baseUrl)}/v1/documents/${docId}/chunks`);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json();
}

export async function deleteDocument(baseUrl: string, docId: string): Promise<void> {
  const res = await fetch(`${cleanBase(baseUrl)}/v1/documents/${docId}`, {
    method: "DELETE",
  });
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err.error || `Delete failed (HTTP ${res.status})`);
  }
}

export async function retrieveChunks(
  baseUrl: string,
  query: string,
  options: {
    topK?: number;
    collectionId?: string;
    docIds?: string[];
    rerank?: boolean;
  } = {}
): Promise<RetrieveResponse> {
  const res = await fetch(`${cleanBase(baseUrl)}/v1/retrieve`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      query,
      top_k: options.topK ?? 4,
      rerank: options.rerank ?? false,
      filters: {
        collection_id: options.collectionId || null,
        doc_ids: options.docIds && options.docIds.length > 0 ? options.docIds : null,
      },
    }),
  });
  const data = await res.json();
  if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
  return data;
}

export async function streamGenerate(
  baseUrl: string,
  payload: {
    query: string;
    messages: ChatHistoryMessage[];
    topK: number;
    collectionId: string;
    docIds?: string[];
  },
  callbacks: {
    onSources: (sources: SourceCitation[]) => void;
    onToken: (delta: string) => void;
    onDone: (done: GenerateDoneEvent) => void;
    onError: (message: string) => void;
  },
  signal?: AbortSignal
): Promise<void> {
  const res = await fetch(`${cleanBase(baseUrl)}/v1/generate`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    signal,
    body: JSON.stringify({
      query: payload.query,
      messages: payload.messages,
      top_k: payload.topK,
      filters: {
        collection_id: payload.collectionId || null,
        doc_ids: payload.docIds && payload.docIds.length > 0 ? payload.docIds : null,
      },
      stream: true,
    }),
  });

  if (!res.ok || !res.body) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err.error || `Generation failed (HTTP ${res.status})`);
  }

  const reader = res.body.getReader();
  const decoder = new TextDecoder("utf-8");
  let buffer = "";
  let currentEvent = "message";

  while (true) {
    const { done, value } = await reader.read();
    if (done) break;

    buffer += decoder.decode(value, { stream: true });
    const lines = buffer.split("\n");
    buffer = lines.pop() ?? "";

    for (const rawLine of lines) {
      const line = rawLine.trimEnd();
      if (line === "") {
        currentEvent = "message";
      } else if (line.startsWith("event:")) {
        currentEvent = line.slice(6).trim();
      } else if (line.startsWith("data:")) {
        const rawData = line.slice(5).trim();
        if (!rawData) continue;
        const parsed = JSON.parse(rawData);
        if (currentEvent === "sources") {
          callbacks.onSources(parsed as SourceCitation[]);
        } else if (currentEvent === "token") {
          callbacks.onToken(parsed.delta ?? "");
        } else if (currentEvent === "done") {
          callbacks.onDone(parsed as GenerateDoneEvent);
        } else if (currentEvent === "error") {
          callbacks.onError(parsed.error || "Upstream LLM stream error");
        }
      }
    }
  }
}

export async function getDashboard(baseUrl: string): Promise<DashboardSnapshot> {
  const res = await fetch(`${cleanBase(baseUrl)}/v1/dashboard`);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json();
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}
