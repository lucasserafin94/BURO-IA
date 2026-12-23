import { useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { Icon } from './Icon';

export function FollowLatest({
  children,
  label,
  latestLabel,
}: {
  children: ReactNode;
  label: string;
  latestLabel: string;
}) {
  const scroller = useRef<HTMLDivElement>(null);
  const scrollContent = useRef<HTMLDivElement>(null);
  const followLatest = useRef(true);
  const [showLatest, setShowLatest] = useState(false);

  useLayoutEffect(() => {
    const el = scroller.current;
    const content = scrollContent.current;
    if (!el || !content) return;
    el.scrollTop = el.scrollHeight;
    // Tool events, images, and markdown can resize the chat without a text delta.
    const observer = new ResizeObserver(() => {
      if (followLatest.current) el.scrollTop = el.scrollHeight;
      else setShowLatest(el.scrollHeight - el.clientHeight - el.scrollTop > 24);
    });
    observer.observe(el);
    observer.observe(content);
    return () => observer.disconnect();
  }, []);

  return (
    <div className="chat-viewport">
      <div
        className="chat-scroll"
        ref={scroller}
        role="region"
        tabIndex={0}
        aria-label={label}
        onScroll={({ currentTarget: el }) => {
          const away = el.scrollHeight - el.clientHeight - el.scrollTop > 24;
          followLatest.current = !away;
          setShowLatest(away);
        }}
      >
        <div ref={scrollContent}>{children}</div>
      </div>
      {showLatest && (
        <button
          type="button"
          className="icon-btn chat-jump-latest"
          title={latestLabel}
          aria-label={latestLabel}
          onClick={() => {
            const el = scroller.current;
            if (!el) return;
            followLatest.current = true;
            el.scrollTop = el.scrollHeight;
            setShowLatest(false);
            el.focus({ preventScroll: true });
          }}
        >
          <Icon name="chevronDown" size={19} />
        </button>
      )}
    </div>
  );
}
