import React from 'react';
import { FileText } from 'lucide-react';

export interface UploadedTempAttachment {
  dist_id?: string;
  distribute_phase?: 'distributing' | 'completed' | 'failed';
  distributed_bytes?: number;
  size?: number;
  filename?: string;
  agent_path: string;
  rel_path: string;
  raw_url: string;
  is_image: boolean;
}

export interface DistributingFileStatus {
  dist_id: string;
  room_id: string;
  node_id: string;
  rel_path: string;
  filename: string;
  agent_path: string;
  phase: 'distributing' | 'completed' | 'failed';
  distributed_bytes: number;
  total_bytes: number;
  error?: string;
}

export interface PendingAttachmentItem {
  id: string;
  file: File;
  previewUrl: string | null;
  isImage: boolean;
  status: 'uploading_server' | 'distributing_node' | 'ready' | 'failed';
  uploaded?: UploadedTempAttachment;
  distributedBytes?: number;
  totalBytes?: number;
  error?: string;
}

function agentPathToTmpRelPath(agentPath: string): string {
  const trimmed = agentPath.trim();
  if (trimmed.startsWith('.ragents-tmp/')) {
    return trimmed.slice('.ragents-tmp/'.length);
  }
  return trimmed.replace(/^\/+/, '');
}

interface ExtractedAttachment {
  kind: 'Image' | 'File';
  agentPath: string;
  relPath: string;
  rawUrl: string;
}

export function extractAttachmentsFromText(
  text: string,
  roomId?: string | null
): { bodyText: string; attachments: ExtractedAttachment[] } {
  if (!roomId) {
    return { bodyText: text, attachments: [] };
  }
  const pattern = /\[Attached (Image|File):\s*([^\]]+)\]/g;
  const attachments: ExtractedAttachment[] = [];
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(text)) !== null) {
    const agentPath = match[2].trim();
    const relPath = agentPathToTmpRelPath(agentPath);
    const rawUrl = `/api/v1/ext/workspace_fs/rooms/${encodeURIComponent(
      roomId
    )}/raw?zone=tmp&path=${encodeURIComponent(relPath)}`;
    attachments.push({
      kind: match[1] as 'Image' | 'File',
      agentPath,
      relPath,
      rawUrl,
    });
  }
  if (attachments.length === 0) {
    return { bodyText: text, attachments: [] };
  }
  const bodyText = text.replace(pattern, '').trim();
  return { bodyText, attachments };
}

export const MessageAttachmentsGrid: React.FC<{
  attachments: ExtractedAttachment[];
}> = React.memo(({ attachments }) => {
  if (attachments.length === 0) return null;
  return (
    <div className="flex flex-wrap gap-2 pt-1">
      {attachments.map((item, idx) => {
        if (item.kind === 'Image') {
          return (
            <a
              key={`${item.agentPath}-${idx}`}
              href={item.rawUrl}
              target="_blank"
              rel="noreferrer"
              className="group/att block rounded-xl overflow-hidden border border-[var(--border-subtle)] bg-[var(--bg-surface)] max-w-[240px] hover:border-blue-500/50 transition-colors"
              title={`点击查看原图 · Agent 读取路径: ${item.agentPath}`}
            >
              <img
                src={item.rawUrl}
                alt={item.agentPath}
                loading="lazy"
                className="max-h-44 w-auto object-contain bg-black/5 dark:bg-white/5 mx-auto"
              />
              <div className="px-2 py-1 text-[10px] font-mono-code text-[var(--text-muted)] truncate border-t border-[var(--border-subtle)]">
                🖼️ {item.agentPath}
              </div>
            </a>
          );
        }
        return (
          <a
            key={`${item.agentPath}-${idx}`}
            href={`${item.rawUrl}&download=1`}
            target="_blank"
            rel="noreferrer"
            className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs font-mono-code text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
          >
            <FileText className="w-3.5 h-3.5 text-blue-500 shrink-0" />
            <span className="truncate max-w-[220px]">{item.agentPath}</span>
          </a>
        );
      })}
    </div>
  );
});
MessageAttachmentsGrid.displayName = 'MessageAttachmentsGrid';

