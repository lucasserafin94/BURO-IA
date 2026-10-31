// Reads files picked on the phone (photos, documents, voice recordings).
import { Platform } from 'react-native';
import type { AttachmentKind } from '@buro/protocol';

/** Same limit as files picked on the computer. */
export const MAX_FILE_BYTES = 50 * 1024 * 1024;

export async function readBytes(uri: string): Promise<Uint8Array> {
  if (Platform.OS === 'web') {
    return new Uint8Array(await (await fetch(uri)).arrayBuffer());
  }
  const { File } = await import('expo-file-system');
  return new File(uri).bytes();
}

export function kindOf(name: string, mime?: string | null): AttachmentKind {
  const n = name.toLowerCase();
  const m = (mime ?? '').toLowerCase();
  if (m.startsWith('image/') || /\.(png|jpe?g|webp|gif|heic)$/.test(n)) return 'image';
  if (m.startsWith('audio/') || /\.(m4a|aac|mp3|wav|ogg|flac)$/.test(n)) return 'audio';
  if (m.startsWith('video/') || /\.(mp4|mov|webm)$/.test(n)) return 'video';
  if (m === 'application/pdf' || n.endsWith('.pdf')) return 'pdf';
  if (/\.(ts|tsx|js|py|rs|java|c|cpp|cs|go|rb|php|html|css|json|sql|sh)$/.test(n)) return 'code';
  if (m.startsWith('text/') || /\.(txt|md|csv|log)$/.test(n)) return 'text';
  return 'other';
}
