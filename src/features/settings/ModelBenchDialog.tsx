import { useCallback, useEffect, useState } from "react";
import { Gauge, Play, RefreshCw, X } from "lucide-react";
import {
  benchModel,
  listBenchModels,
  type BenchModel,
  type BenchResult,
} from "../../lib/ipc/modelBench";
import { logError } from "../../lib/logging";

interface ModelBenchDialogProps {
  open: boolean;
  onClose: () => void;
}

const KIND_LABEL: Record<string, string> = {
  ollama: "Ollama",
  llama: "llama.cpp",
  openai: "OpenAI互換",
  gemini: "Gemini",
};

function speedColor(value: number): string {
  if (value >= 20) return "text-[var(--ok)]";
  if (value >= 5) return "text-[var(--warn)]";
  return "text-[var(--error)]";
}

function seconds(ms: number): string {
  return `${(ms / 1000).toFixed(2)}s`;
}

export default function ModelBenchDialog({
  open,
  onClose,
}: ModelBenchDialogProps) {
  const [models, setModels] = useState<BenchModel[]>([]);
  const [results, setResults] = useState<Record<string, BenchResult>>({});
  const [running, setRunning] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [note, setNote] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setNote(null);
    try {
      setModels(await listBenchModels());
    } catch (error) {
      void logError("model_bench_list", error);
      setNote(`モデル一覧を取得できませんでした: ${String(error)}`);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (open) void load();
  }, [open, load]);

  if (!open) return null;

  const runOne = async (target: BenchModel) => {
    if (running) return;
    setRunning(target.id);
    setNote(null);
    try {
      const result = await benchModel(target);
      setResults((current) => ({ ...current, [target.id]: result }));
    } catch (error) {
      void logError("model_bench_run", error);
      setNote(`測定できませんでした: ${String(error)}`);
    } finally {
      setRunning(null);
    }
  };

  // Sequential on purpose: parallel runs would compete for the same GPU.
  const runAll = async () => {
    for (const target of models) {
      await runOne(target);
    }
  };

  const failures = Object.values(results).filter((result) => result.error);

  return (
    <div className="fixed inset-0 z-[60] flex items-center justify-center bg-black/60 p-4">
      <div className="flex h-[80vh] w-full max-w-[900px] flex-col overflow-hidden rounded-xl border border-[var(--border-strong)] bg-[var(--bg-base)] shadow-2xl">
        <header className="flex shrink-0 items-center gap-2 border-b border-[var(--border-subtle)] px-4 py-3">
          <Gauge size={15} className="text-[var(--accent)]" />
          <h3 className="text-sm font-medium">モデル速度チェック</h3>
          <span className="text-[10px] text-[var(--text-muted)]">
            同じプロンプトで初回トークンと生成速度を測ります（思考はオフ・設定中の Ollama URL から取得）
          </span>
          <button
            type="button"
            onClick={onClose}
            className="ml-auto rounded-md p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
          >
            <X size={14} />
          </button>
        </header>

        <div className="flex shrink-0 items-center gap-2 border-b border-[var(--border-subtle)] px-4 py-2">
          <button
            type="button"
            onClick={() => void load()}
            disabled={loading || running !== null}
            className="flex items-center gap-1 rounded-md border border-[var(--border-strong)] px-2 py-1 text-[10px] text-[var(--text-secondary)] transition hover:text-[var(--accent)] disabled:opacity-40"
          >
            <RefreshCw size={10} /> 一覧を更新
          </button>
          <button
            type="button"
            onClick={() => void runAll()}
            disabled={loading || running !== null || models.length === 0}
            className="flex items-center gap-1 rounded-md border border-[var(--accent-dim)] px-2 py-1 text-[10px] text-[var(--accent)] transition hover:bg-[var(--bg-hover)] disabled:opacity-40"
          >
            <Play size={10} /> すべて測定
          </button>
          <span className="ml-auto text-[10px] text-[var(--text-muted)]">
            {loading ? "読み込み中…" : `${models.length} モデル`}
          </span>
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto p-3">
          {models.length === 0 && !loading ? (
            <p className="text-[11px] leading-relaxed text-[var(--text-muted)]">
              測定できるモデルが見つかりません。設定 → プロバイダ の
              「Ollama URL」と「llama.cpp URL」が、起動中のサーバーを指しているか
              確認してください。
            </p>
          ) : (
            <table className="w-full border-collapse text-[11px]">
              <thead>
                <tr className="text-[10px] text-[var(--text-muted)]">
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1 text-left">
                    モデル
                  </th>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1 text-left">
                    種別
                  </th>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1 text-right">
                    初回トークン
                  </th>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1 text-right">
                    生成速度
                  </th>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1 text-right">
                    合計
                  </th>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1 text-right">
                    操作
                  </th>
                </tr>
              </thead>
              <tbody>
                {models.map((target) => {
                  const result = results[target.id];
                  return (
                    <tr key={target.id} className="align-middle">
                      <td
                        className="max-w-[260px] truncate px-2 py-1 text-[var(--text-primary)]"
                        title={target.model}
                      >
                        {target.label}
                      </td>
                      <td className="whitespace-nowrap px-2 py-1 text-[var(--text-muted)]">
                        {KIND_LABEL[target.kind] ?? target.kind}
                      </td>
                      <td className="px-2 py-1 text-right text-[var(--text-secondary)]">
                        {result && result.ok ? seconds(result.ttftMs) : "—"}
                      </td>
                      <td
                        className={`whitespace-nowrap px-2 py-1 text-right ${
                          result?.ok
                            ? speedColor(result.tokPerSec)
                            : "text-[var(--text-muted)]"
                        }`}
                      >
                        {result
                          ? result.ok
                            ? `${result.tokPerSec.toFixed(1)} tok/s`
                            : "失敗"
                          : "—"}
                      </td>
                      <td className="px-2 py-1 text-right text-[var(--text-secondary)]">
                        {result ? `${(result.totalMs / 1000).toFixed(1)}s` : "—"}
                      </td>
                      <td className="px-2 py-1 text-right">
                        <button
                          type="button"
                          onClick={() => void runOne(target)}
                          disabled={running !== null}
                          className="rounded border border-[var(--border-subtle)] px-1.5 py-0.5 text-[10px] text-[var(--text-muted)] transition hover:text-[var(--accent)] disabled:opacity-40"
                        >
                          {running === target.id ? "測定中…" : "測定"}
                        </button>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}

          {note && (
            <p className="pt-2 text-[10px] text-[var(--error)]">{note}</p>
          )}
          {failures.length > 0 && (
            <ul className="space-y-0.5 pt-2">
              {failures.map((result) => (
                <li key={result.id} className="text-[10px] text-[var(--error)]">
                  {result.model}: {result.error}
                </li>
              ))}
            </ul>
          )}
        </div>

        <footer className="shrink-0 border-t border-[var(--border-subtle)] px-4 py-2 text-[10px] leading-relaxed text-[var(--text-muted)]">
          初回トークンはプロンプト処理を含む待ち時間、生成速度は最初と最後の
          トークンの間で計算しています（1回のストリーム受信を1トークンとして概算）。
          同じマシン・同じプロンプトでの比較用なので、VRAM に載らないモデルは
          実際の利用時と同じく遅く出ます。
        </footer>
      </div>
    </div>
  );
}
