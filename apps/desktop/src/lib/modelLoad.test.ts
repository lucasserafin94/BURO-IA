import { describe, expect, it } from 'vitest';
import type { ModelLoadInfo } from '@buro/shared-types';
import { EMPTY_LOAD, contextNote, gpuLayersFor, gpuMode, validateLoad } from './modelLoad';

const info: ModelLoadInfo = { maxContext: 32_768, layers: 36, templates: ['chatml', 'llama3'], warning: null };

describe('validateLoad', () => {
  it('accepts the automatic settings and valid choices', () => {
    expect(validateLoad(EMPTY_LOAD, info)).toBeNull();
    expect(
      validateLoad(
        { contextLength: 16_384, gpuLayers: 20, kvCache: 'q8_0', flashAttention: true, chatTemplate: 'chatml' },
        info,
      ),
    ).toBeNull();
    expect(validateLoad({ ...EMPTY_LOAD, gpuLayers: 'all' }, info)).toBeNull();
  });

  it('refuses a context out of range', () => {
    expect(validateLoad({ ...EMPTY_LOAD, contextLength: 100 }, info)).toMatch(/contexto/);
    expect(validateLoad({ ...EMPTY_LOAD, contextLength: 4_000_000 }, info)).toMatch(/contexto/);
    expect(validateLoad({ ...EMPTY_LOAD, contextLength: 4096.5 }, info)).toMatch(/contexto/);
  });

  it('refuses impossible GPU layers', () => {
    expect(validateLoad({ ...EMPTY_LOAD, gpuLayers: -1 }, info)).toMatch(/camadas/);
    expect(validateLoad({ ...EMPTY_LOAD, gpuLayers: 1000 }, info)).toMatch(/camadas/);
    expect(validateLoad({ ...EMPTY_LOAD, gpuLayers: 2.5 }, info)).toMatch(/camadas/);
  });

  it('only accepts the built-in templates the backend lists', () => {
    expect(validateLoad({ ...EMPTY_LOAD, chatTemplate: 'C:\\t.jinja' }, info)).toMatch(/desconhecido/);
    expect(validateLoad({ ...EMPTY_LOAD, chatTemplate: 'llama3' }, info)).toBeNull();
  });
});

describe('validateLoad with flash attention off', () => {
  it('refuses the 8-bit context memory, which needs flash attention', () => {
    expect(validateLoad({ ...EMPTY_LOAD, kvCache: 'q8_0', flashAttention: false }, info)).toMatch(/8 bits/);
    expect(validateLoad({ ...EMPTY_LOAD, kvCache: 'f16', flashAttention: false }, info)).toBeNull();
    expect(validateLoad({ ...EMPTY_LOAD, kvCache: 'q8_0', flashAttention: null }, info)).toBeNull();
  });
});

describe('GPU layers mode', () => {
  it('maps the select to the stored value and back', () => {
    expect(gpuMode(EMPTY_LOAD)).toBe('auto');
    expect(gpuMode({ ...EMPTY_LOAD, gpuLayers: 'all' })).toBe('all');
    expect(gpuMode({ ...EMPTY_LOAD, gpuLayers: 0 })).toBe('count');
    expect(gpuLayersFor('auto', 36)).toBeNull();
    expect(gpuLayersFor('all', 36)).toBe('all');
    expect(gpuLayersFor('count', 36)).toBe(36);
    expect(gpuLayersFor('count', null)).toBe(0);
  });
});

describe('contextNote', () => {
  it('says when the context will be clamped to the model', () => {
    expect(contextNote({ ...EMPTY_LOAD, contextLength: 65_536 }, info)).toMatch(/32\.768/);
    expect(contextNote({ ...EMPTY_LOAD, contextLength: 16_384 }, info)).toBeNull();
    expect(contextNote({ ...EMPTY_LOAD, contextLength: 65_536 }, null)).toBeNull();
  });
});
