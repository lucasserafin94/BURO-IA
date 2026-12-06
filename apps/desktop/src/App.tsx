import { useEffect, type CSSProperties } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';
import type { ChatEventEnvelope, DownloadState, Theme } from '@buro/shared-types';
import { api, CHAT_EVENT, DOWNLOAD_EVENT, errorMessage, JOB_EVENT } from './lib/ipc';
import { applyBackgroundEvent, applyJobEvent, qk } from './lib/chat';
import { useDownloads, useUi } from './store/ui';
import { Sidebar } from './components/Sidebar';
import { ChatView } from './components/ChatView';
import { Onboarding } from './components/Onboarding';
import { SettingsDialog } from './components/Settings';
import { Logo } from './components/Icon';
import { InfoPanel } from './components/InfoPanel';
import { BrowserPanel } from './components/BrowserPanel';
import { CanvasPanel } from './components/Canvas';
import { useCanvas } from './lib/canvas';
import { ActivityPanel } from './components/ActivityPanel';
import { UpdateBanner } from './components/Updates';
import { ApprovalNotice } from './components/ApprovalNotice';
import { ChatCompletionNotice } from './components/ChatCompletionNotice';

function useTheme(theme: Theme | undefined) {
  useEffect(() => {
    const root = document.documentElement;
    if (!theme || theme === 'system') root.removeAttribute('data-theme');
    else root.setAttribute('data-theme', theme);
  }, [theme]);
}

/** Mirrors backend download progress into the store for every screen. */
function useDownloadEvents() {
  const qc = useQueryClient();
  const upsert = useDownloads((s) => s.upsert);
  const setAll = useDownloads((s) => s.setAll);
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void api.listDownloads().then((l) => !disposed && setAll(l));
    void listen<DownloadState>(DOWNLOAD_EVENT, (e) => {
      upsert(e.payload);
      if (e.payload.status === 'completed') {
        void qc.invalidateQueries({ queryKey: qk.installed });
        void qc.invalidateQueries({ queryKey: ['recommendations'] });
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [qc, upsert, setAll]);
}

/** Chat events for requests that run in the background (resumed installs). */
function useBackgroundChatEvents() {
  const qc = useQueryClient();
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<ChatEventEnvelope>(CHAT_EVENT, (e) => {
      applyBackgroundEvent(qc, e.payload.conversationId, e.payload.event);
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [qc]);
}

/** Background work of a team (Guru), on its own channel. */
function useJobEvents() {
  const qc = useQueryClient();
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<ChatEventEnvelope>(JOB_EVENT, (e) => {
      applyJobEvent(qc, e.payload.conversationId, e.payload.event);
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [qc]);
}

export function App() {
  const settings = useQuery({ queryKey: qk.settings, queryFn: api.getSettings });
  const settingsOpen = useUi((s) => s.settingsOpen);
  const panelOpen = useUi((s) => s.panelOpen);
  const sidebarOpen = useUi((s) => s.sidebarOpen);
  const browserOpen = useUi((s) => s.browserOpen);
  const activityOpen = useUi((s) => s.activityOpen);
  const activityWidth = useUi((s) => s.activityWidth);
  const activeId = useUi((s) => s.activeConversationId);
  const canvasFor = useCanvas((s) => s.openFor);
  // The canvas belongs to one conversation: it shows only while that one is open.
  const canvasOpen = !!canvasFor && canvasFor === activeId;
  const side = browserOpen || activityOpen || canvasOpen;
  const activityVisible = activityOpen && !browserOpen && !canvasOpen;
  useTheme(settings.data?.theme);
  useDownloadEvents();
  useBackgroundChatEvents();
  useJobEvents();

  if (settings.isLoading) {
    return (
      <div className="splash">
        <Logo size={48} />
      </div>
    );
  }
  if (settings.error || !settings.data) {
    return (
      <div className="splash">
        <p className="error-text">Não foi possível iniciar: {errorMessage(settings.error)}</p>
      </div>
    );
  }
  if (!settings.data.onboardingCompleted) {
    return <Onboarding settings={settings.data} />;
  }
  return (
    <div
      className={`shell${side ? ' with-browser' : panelOpen ? ' with-panel' : ''}${sidebarOpen ? '' : ' no-sidebar'}`}
      style={
        activityVisible
          ? ({ '--side-column': `clamp(min(280px, 48vw), ${activityWidth}px, 54vw)` } as CSSProperties)
          : undefined
      }
    >
      {sidebarOpen && <Sidebar />}
      <ChatView />
      {browserOpen ? (
        <BrowserPanel />
      ) : canvasOpen && canvasFor ? (
        <CanvasPanel conversationId={canvasFor} />
      ) : activityOpen ? (
        <ActivityPanel />
      ) : (
        panelOpen && <InfoPanel />
      )}
      {settingsOpen && <SettingsDialog settings={settings.data} />}
      <UpdateBanner />
      <ApprovalNotice />
      <ChatCompletionNotice />
    </div>
  );
}
