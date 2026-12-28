// The in-app LLM ad classifier's words: Settings →
// Defaults → Ad classifier, the verdict lines on ad cards, the "fell back
// to keywords" note. Pure functions; the key never reaches the front end
// after it is saved (status says only whether one is set).

import { categoryWords } from './logs';

export interface ClassifierPreset { id: string; label: string; base_url: string; default_model: string; needs_key: boolean; local: boolean; terms_url: string }
export interface ClassifierStatus {
  mode: 'off' | 'preset' | 'custom';
  enabled: boolean;
  provider: string;
  provider_label: string;
  base_url?: string | null;
  model?: string | null;
  by?: string | null;
  key_set: boolean;
  key_store: string;
  needs_key: boolean;
  local: boolean;
  sends_text_off_this_computer: boolean;
  terms_url?: string | null;
  problem?: string | null;
  prompt_version: number;
  presets: ClassifierPreset[];
}
export interface ClassifierTest { ok: boolean; by?: string; model?: string; secs?: number; category?: string; confidence?: string; error?: string; prompt_version?: number }
export interface Verdict { by: string; category: string; confidence: string; reason: string; classifier?: string; alt?: { by: string; category: string; confidence: string; reason: string; disagree: boolean } | null }
export interface ClassifierRun { by: string; status: 'ok' | 'cached' | 'fallback'; items: number; verdicts: number; fallback_items: number; reason?: string | null; track: string; track_name: string; prompt_tokens?: number | null; completion_tokens?: number | null }

/** Tokens a typical episode sends: the prompt (~900) plus 20–60 short
 * candidate lines, and the verdicts back (measured on real promos). */
export const TOKENS_PER_EPISODE = '3,000–6,000';

export const MODE_CHOICES: { mode: ClassifierStatus['mode']; title: string; note: string }[] = [
  { mode: 'off', title: 'Off — keywords only', note: 'nothing leaves your PC' },
  { mode: 'preset', title: 'Provider preset', note: 'OpenAI · Google Gemini · OpenRouter · Anthropic · Ollama · LM Studio' },
  { mode: 'custom', title: 'Custom OpenAI-compatible URL', note: 'any endpoint you run or rent' },
];

/** The privacy and cost notes for a status. */
export function privacyNotes(st: Pick<ClassifierStatus, 'mode' | 'local' | 'provider_label' | 'base_url'>): { kind: 'info' | 'warn'; text: string }[] {
  if (st.mode === 'off') return [{ kind: 'info', text: 'Ads are classified by keywords on this computer. Nothing is sent anywhere.' }];
  const out: { kind: 'info' | 'warn'; text: string }[] = [
    { kind: 'info', text: 'Only the transcript text of ad and promo candidates is sent, with their times — never audio, file names or project data. Results are cached by transcript, model and prompt version, so re-running is free. If the model does not answer, the keywords decide and Review says so.' },
  ];
  if (st.local) out.push({ kind: 'info', text: 'Local model: nothing leaves your PC.' });
  else {
    const who = st.mode === 'custom' ? (st.base_url ? hostOf(st.base_url) : 'that address') : st.provider_label;
    out.push({ kind: 'warn', text: `Transcript text is sent to ${who} and billed to your key: about ${TOKENS_PER_EPISODE} tokens per episode.` });
  }
  return out;
}

export function hostOf(url: string): string {
  const m = /^[a-z]+:\/\/(?:[^@/]*@)?([^/:?#]+)/i.exec(url);
  return m ? m[1] : url;
}

/** What the key field says; never the key or any of its characters. */
export function keyWords(st: Pick<ClassifierStatus, 'mode' | 'needs_key' | 'key_set' | 'key_store' | 'local'>): string {
  if (st.key_set) return `saved in ${st.key_store}`;
  if (st.mode === 'preset' && !st.needs_key) return 'not needed for local models';
  if (st.mode === 'custom') return st.local ? 'not needed for most local servers' : 'none saved (add one if the endpoint needs it)';
  return 'none saved — needed for this provider';
}

/** "Test connection" result in words. */
export function testWords(t: ClassifierTest): string {
  if (!t.ok) return `✗ ${t.error ?? 'failed'}`;
  return `✓ Connected · answered in ${(t.secs ?? 0).toFixed(1)} s · ${categoryWords(t.category ?? 'none')} · prompt version ${t.prompt_version ?? 1}`;
}

/** `llm:openai/gpt-4o-mini` → "gpt-4o-mini (OpenAI)". */
export function classifierName(by: string, presets: { id: string; label: string }[] = []): string {
  if (!by.startsWith('llm:')) return by === 'offline' ? 'Keywords' : by === 'signature' ? 'Season signature' : by === 'claude' ? 'Claude' : by === 'user' ? 'You' : by;
  const rest = by.slice(4);
  const i = rest.indexOf('/');
  const provider = i < 0 ? rest : rest.slice(0, i);
  const model = i < 0 ? '' : rest.slice(i + 1);
  const label = presets.find((p) => p.id === provider)?.label ?? (provider === 'custom' ? 'custom' : provider);
  return model ? `${model} (${label})` : label;
}

/** One line when the verdicts agree (or there is only one), null
 * when they disagree (the card shows both boxes). */
export function verdictLine(v: Verdict | null | undefined): string | null {
  if (!v) return null;
  const isLlm = v.by.startsWith('llm:') || (v.classifier ?? '').startsWith('llm:');
  if (!isLlm) return null;
  if (v.alt?.disagree) return null;
  const main = `LLM: ${categoryWords(v.category)}, ${v.confidence}`;
  return v.alt ? `${main} · Keywords: ${categoryWords(v.alt.category)}` : main;
}

/** The two boxes of a disagreement. */
export function verdictBoxes(v: Verdict | null | undefined, presets: { id: string; label: string }[] = []): { head: string; what: string; detail: string }[] | null {
  if (!v?.alt?.disagree) return null;
  return [
    { head: `LLM · ${classifierName(v.classifier || v.by, presets)}`, what: categoryWords(v.category), detail: `${v.confidence}${v.reason ? ` · "${v.reason}"` : ''}` },
    { head: 'Keywords', what: categoryWords(v.alt.category), detail: v.alt.reason },
  ];
}

/** "Fell back to keywords …" for runs that did. */
export function fallbackNotes(runs: ClassifierRun[] | null | undefined): { track: string; text: string }[] {
  return (runs ?? [])
    .filter((r) => r.status === 'fallback' || r.fallback_items > 0)
    .map((r) => ({
      track: r.track,
      text: `Fell back to keywords for ${r.fallback_items} ${r.fallback_items === 1 ? 'candidate' : 'candidates'}${(runs ?? []).length > 1 ? ` (${r.track_name})` : ''}: ${r.reason ?? 'no answer'}. Verdicts there say "Keywords".`,
    }));
}
