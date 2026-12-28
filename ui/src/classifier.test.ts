import { describe, expect, it } from 'vitest';
import { classifierName, fallbackNotes, keyWords, MODE_CHOICES, privacyNotes, testWords, verdictBoxes, verdictLine, type ClassifierRun, type Verdict } from './classifier';

const presets = [{ id: 'openai', label: 'OpenAI' }, { id: 'ollama', label: 'Ollama (local)' }];

describe('ad classifier settings', () => {
  it('settings words per mode', () => {
    expect(MODE_CHOICES.map((m) => m.title)).toEqual(['Off — keywords only', 'Provider preset', 'Custom OpenAI-compatible URL']);
    expect(privacyNotes({ mode: 'off', local: true, provider_label: '', base_url: null })[0].text).toContain('Nothing is sent');
    const cloud = privacyNotes({ mode: 'preset', local: false, provider_label: 'OpenAI', base_url: 'https://api.openai.com/v1' });
    expect(cloud[0].text).toContain('never audio');
    expect(cloud[1]).toEqual({ kind: 'warn', text: 'Transcript text is sent to OpenAI and billed to your key: about 3,000–6,000 tokens per episode.' });
    const local = privacyNotes({ mode: 'preset', local: true, provider_label: 'Ollama (local)', base_url: 'http://localhost:11434/v1' });
    expect(local[1].text).toBe('Local model: nothing leaves your PC.');
    const custom = privacyNotes({ mode: 'custom', local: false, provider_label: 'Custom', base_url: 'https://user:pw@llm.example.org/v1?x=1' });
    expect(custom[1].text).toContain('sent to llm.example.org');
    expect(testWords({ ok: true, secs: 1.84, category: 'telegram_promo', prompt_version: 1 })).toBe('✓ Connected · answered in 1.8 s · Telegram promo · prompt version 1');
    expect(testWords({ ok: false, error: 'HTTP 401: Incorrect API key provided: [redacted]' })).toBe('✗ HTTP 401: Incorrect API key provided: [redacted]');
  });

  it('key is never shown', () => {
    expect(keyWords({ mode: 'preset', needs_key: true, key_set: true, key_store: 'Windows Credential Manager', local: false })).toBe('saved in Windows Credential Manager');
    expect(keyWords({ mode: 'preset', needs_key: true, key_set: false, key_store: 'Windows Credential Manager', local: false })).toBe('none saved — needed for this provider');
    expect(keyWords({ mode: 'preset', needs_key: false, key_set: false, key_store: 'memory', local: true })).toBe('not needed for local models');
  });
});

describe('LLM verdicts in Check', () => {
  const agree: Verdict = { by: 'llm:openai/gpt-4o-mini', classifier: 'llm:openai/gpt-4o-mini', category: 'channel_promo', confidence: 'high', reason: 'own channel', alt: { by: 'offline', category: 'channel_promo', confidence: 'medium', reason: '1 keyword', disagree: false } };
  const disagree: Verdict = { ...agree, category: 'sponsor_ad', reason: 'thanks donors, studio self-promotion', alt: { by: 'offline', category: 'none', confidence: 'low', reason: 'no promotional keyword', disagree: true } };

  it('verdict lines agree and disagree', () => {
    expect(verdictLine(agree)).toBe('LLM: channel promo, high · Keywords: channel promo');
    expect(verdictLine(disagree)).toBeNull();
    expect(verdictLine({ by: 'offline', category: 'none', confidence: 'low', reason: '' })).toBeNull();
    // Relabelled by the user: still says where the guess came from.
    expect(verdictLine({ ...agree, by: 'user' })).toBe('LLM: channel promo, high · Keywords: channel promo');
    expect(verdictBoxes(agree)).toBeNull();
    const b = verdictBoxes(disagree, presets)!;
    expect(b[0]).toEqual({ head: 'LLM · gpt-4o-mini (OpenAI)', what: 'sponsor ad', detail: 'high · "thanks donors, studio self-promotion"' });
    expect(b[1]).toEqual({ head: 'Keywords', what: 'not an ad', detail: 'no promotional keyword' });
    expect(classifierName('llm:ollama/qwen3:14b', presets)).toBe('qwen3:14b (Ollama (local))');
    expect(classifierName('llm:custom/m', presets)).toBe('m (custom)');
    expect(classifierName('offline')).toBe('Keywords');
  });

  it('fallback note', () => {
    const r = (p: Partial<ClassifierRun>): ClassifierRun => ({ by: 'llm:ollama/qwen3:14b', status: 'ok', items: 5, verdicts: 5, fallback_items: 0, track: 't1', track_name: 'Ukrainian', ...p });
    expect(fallbackNotes([r({})])).toEqual([]);
    expect(fallbackNotes([r({ status: 'fallback', fallback_items: 3, reason: 'no answer: connection refused' })])).toEqual([
      { track: 't1', text: 'Fell back to keywords for 3 candidates: no answer: connection refused. Verdicts there say "Keywords".' },
    ]);
    expect(fallbackNotes([r({ fallback_items: 1, reason: 'the reply left out 1 of 5 item(s)' }), r({ track: 't2', track_name: 'Ukrainian 2' })])[0].text)
      .toBe('Fell back to keywords for 1 candidate (Ukrainian): the reply left out 1 of 5 item(s). Verdicts there say "Keywords".');
    expect(fallbackNotes(undefined)).toEqual([]);
  });
});
