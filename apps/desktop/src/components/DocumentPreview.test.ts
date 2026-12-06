import { describe, expect, it } from 'vitest';
import { canPreview, isDocument, parseSheets, parseSlides } from './DocumentPreview';

describe('document preview', () => {
  it('turns the extracted sheets into grids', () => {
    const sheets = parseSheets('Planilha: Vendas\nMês | Total\nJan | 10\n\nPlanilha: Resumo\nSoma | 30\n');
    expect(sheets).toEqual([
      {
        name: 'Vendas',
        rows: [
          ['Mês', 'Total'],
          ['Jan', '10'],
        ],
      },
      { name: 'Resumo', rows: [['Soma', '30']] },
    ]);
  });

  it('turns the extracted slides into cards', () => {
    const slides = parseSlides('Slide 1:\nPlano 2027\nEquipe\n\nSlide 2: Metas\ncrescer\n');
    expect(slides).toEqual([
      { number: 1, lines: ['Plano 2027', 'Equipe'] },
      { number: 2, lines: ['Metas', 'crescer'] },
    ]);
  });

  it('knows which files have a preview', () => {
    expect(canPreview('relatorio.DOCX')).toBe(true);
    expect(canPreview('notas.md')).toBe(true);
    expect(canPreview('foto.png')).toBe(false);
    expect(isDocument('a.pdf')).toBe(true);
    expect(isDocument('a.txt')).toBe(false);
  });
});
