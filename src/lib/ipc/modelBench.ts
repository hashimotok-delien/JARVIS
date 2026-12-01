import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./app";

export interface BenchModel {
  id: string;
  /** "ollama" | "openai" | "gemini" */
  kind: string;
  label: string;
  model: string;
  baseUrl: string;
}

export interface BenchResult {
  id: string;
  kind: string;
  model: string;
  ok: boolean;
  error: string | null;
  /** Time until the first streamed token. */
  ttftMs: number;
  totalMs: number;
  tokens: number;
  chars: number;
  tokPerSec: number;
}

export async function listBenchModels(): Promise<BenchModel[]> {
  if (!isTauri) return [];
  return invoke<BenchModel[]>("list_bench_models");
}

export async function benchModel(target: BenchModel): Promise<BenchResult> {
  return invoke<BenchResult>("bench_model", {
    id: target.id,
    kind: target.kind,
    model: target.model,
    baseUrl: target.baseUrl,
  });
}
