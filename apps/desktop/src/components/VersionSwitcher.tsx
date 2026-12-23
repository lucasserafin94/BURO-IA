import type { Message, TurnVersions } from '@buro/shared-types';
import { Icon } from './Icon';

/** Where the switcher of each turn goes, by the message it comes after. */
interface SwitcherPlaces {
  /** Under the answer: the last message of the turn. */
  answers: Map<string, TurnVersions>;
  /** Under the question: it was edited, or has no answer here. */
  questions: Map<string, TurnVersions>;
}

export function switcherPlaces(messages: Message[], turns: TurnVersions[]): SwitcherPlaces {
  const places: SwitcherPlaces = { answers: new Map(), questions: new Map() };
  for (const turn of turns) {
    const question = messages.findIndex((m) => m.id === turn.messageId);
    if (question === -1) continue;
    const next = messages.findIndex((m, i) => i > question && m.role === 'user');
    const answer = messages.slice(question + 1, next === -1 ? undefined : next).at(-1);
    if (answer) places.answers.set(answer.id, turn);
    if (!answer || turn.edited) places.questions.set(turn.messageId, turn);
  }
  return places;
}

/** "‹ 2/3 ›": the versions "Regenerar" and "Editar" kept. */
export function VersionSwitcher({
  turn: { active, total },
  of,
  busy,
  onShow,
}: {
  turn: TurnVersions;
  of: 'answer' | 'question';
  busy: boolean;
  onShow: (version: number) => void;
}) {
  // Not `disabled`: a button that turned off while in use would lose the keyboard's place.
  const step = (label: string, icon: 'chevronLeft' | 'chevronRight', to: number) => {
    const off = busy || to < 1 || to > total;
    return (
      <button
        type="button"
        className="icon-btn tiny"
        aria-label={label}
        title={label}
        aria-disabled={off}
        onClick={() => {
          if (!off) onShow(to);
        }}
      >
        <Icon name={icon} size={14} />
      </button>
    );
  };
  return (
    <div
      className={`version-switch${of === 'question' ? ' question' : ''}`}
      role="group"
      aria-label={of === 'question' ? 'Versões da pergunta' : 'Versões da resposta'}
    >
      {step('Versão anterior', 'chevronLeft', active - 1)}
      <span aria-live="polite">
        <span className="sr-only">Versão </span>
        {active}/{total}
      </span>
      {step('Próxima versão', 'chevronRight', active + 1)}
    </div>
  );
}
