import { describe, expect, it } from 'vitest';
import { speakableText } from './speak';

describe('speakableText', () => {
  it('drops markdown, code and citations', () => {
    const md = '## Título\n\nUse **isto** e `npm i`.\n\n```js\nconsole.log(1)\n```\n- item [1]\n[link](https://x.y)';
    expect(speakableText(md)).toBe('Título Use isto e npm i. (trecho de código) item link');
  });

  it('skips reasoning blocks', () => {
    expect(speakableText('<think>segredo</think>Olá!')).toBe('Olá!');
  });
});
