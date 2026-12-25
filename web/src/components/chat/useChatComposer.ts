import React, { useEffect, useRef, useState } from 'react';
import { Room, SendShortcutMode } from '../../types';
import {
  DistributingFileStatus,
  PendingAttachmentItem,
  UploadedTempAttachment,
} from './attachments';

interface UseChatComposerArgs {
  room: Room | null;
  sendShortcutMode: SendShortcutMode;
  onSendMessage: (content: string, isRealtime: boolean) => void;
  onUploadTempFile?: (file: File) => Promise<UploadedTempAttachment>;
  onSendSubmitted: () => void;
  restoredDraft?: { text: string; seq: number } | null;
}

export function useChatComposer({
  room,
  sendShortcutMode,
  onSendMessage,
  onUploadTempFile,
  onSendSubmitted,
  restoredDraft,
}: UseChatComposerArgs) {
    const [inputText, setInputText] = useState('');
    const [isRealtimeMsg, setIsRealtimeMsg] = useState(false);
    const [mentionBarOpen, setMentionBarOpen] = useState(false);
    const [pendingAttachments, setPendingAttachments] = useState<PendingAttachmentItem[]>([]);
    const [uploadingAttachments, setUploadingAttachments] = useState(false);
    const [roomDistributingFiles, setRoomDistributingFiles] = useState<DistributingFileStatus[]>([]);

    const textareaRef = useRef<HTMLTextAreaElement | null>(null);
    const fileInputRef = useRef<HTMLInputElement | null>(null);
    const isComposingRef = useRef(false);
    const lastCompositionEndTimeRef = useRef(0);

    useEffect(() => {
      if (!restoredDraft || !restoredDraft.text) return;
      setInputText((prev) =>
        prev.trim() ? `${prev}\n${restoredDraft.text}` : restoredDraft.text
      );
      requestAnimationFrame(() => {
        textareaRef.current?.focus();
      });
    }, [restoredDraft?.seq]);

    const startUploadForPendingItem = async (item: PendingAttachmentItem) => {
      if (!onUploadTempFile) return;
      setPendingAttachments((prev) =>
        prev.map((x) =>
          x.id === item.id ? { ...x, status: 'uploading_server', error: undefined } : x
        )
      );
      try {
        const uploaded = await onUploadTempFile(item.file);
        const isReady = uploaded.distribute_phase === 'completed';
        const isFailed = uploaded.distribute_phase === 'failed';
        setPendingAttachments((prev) =>
          prev.map((x) =>
            x.id === item.id
              ? {
                  ...x,
                  uploaded,
                  status: isReady ? 'ready' : isFailed ? 'failed' : 'distributing_node',
                  distributedBytes: uploaded.distributed_bytes ?? 0,
                  totalBytes: uploaded.size ?? item.file.size,
                }
              : x
          )
        );
      } catch (err: any) {
        setPendingAttachments((prev) =>
          prev.map((x) =>
            x.id === item.id
              ? { ...x, status: 'failed', error: err?.message || '上传失败' }
              : x
          )
        );
      }
    };

    useEffect(() => {
      if (!room?.room_id) {
        setRoomDistributingFiles((prev) => (prev.length === 0 ? prev : []));
        return;
      }
      let cancelled = false;
      let timer: ReturnType<typeof setInterval> | null = null;

      const fetchStatus = async () => {
        try {
          const headers: Record<string, string> = {};
          const tok = localStorage.getItem('ragents_auth_token');
          if (tok) headers['Authorization'] = `Bearer ${tok}`;
          const res = await fetch(
            `/api/v1/ext/workspace_fs/rooms/${encodeURIComponent(room.room_id)}/distribute-status`,
            { headers }
          );
          if (!res.ok || cancelled) return;
          const data = await res.json();
          const list: DistributingFileStatus[] = data.distributing_files || [];
          if (cancelled) return;
          const nextActive = list.filter((d) => d.phase !== 'completed');
          setRoomDistributingFiles((prev) => {
            if (prev.length === 0 && nextActive.length === 0) return prev;
            if (JSON.stringify(prev) === JSON.stringify(nextActive)) return prev;
            return nextActive;
          });

          if (list.length > 0) {
            const byId = new Map(list.map((d) => [d.dist_id, d]));
            setPendingAttachments((prev) => {
              if (prev.length === 0) return prev;
              return prev.map((item) => {
                const distId = item.uploaded?.dist_id;
                if (!distId) return item;
                const st = byId.get(distId);
                if (!st) {
                  return item.status === 'distributing_node'
                    ? { ...item, status: 'ready', distributedBytes: item.totalBytes }
                    : item;
                }
                return {
                  ...item,
                  status:
                    st.phase === 'completed'
                      ? 'ready'
                      : st.phase === 'failed'
                      ? 'failed'
                      : 'distributing_node',
                  distributedBytes: st.distributed_bytes,
                  totalBytes: st.total_bytes || item.file.size,
                  error: st.error,
                };
              });
            });
          }

          const hasActive = list.some((d) => d.phase === 'distributing');
          if (!hasActive && timer) {
            clearInterval(timer);
            timer = null;
          }
        } catch (_) {}
      };

      const ensurePolling = () => {
        fetchStatus();
        if (!timer) {
          timer = setInterval(fetchStatus, 450);
        }
      };

      fetchStatus();
      const onUploaded = (ev: any) => {
        if (!ev?.detail?.roomId || ev.detail.roomId === room.room_id) {
          ensurePolling();
        }
      };
      window.addEventListener('ragents-workspace-fs-uploaded', onUploaded);
      return () => {
        cancelled = true;
        if (timer) clearInterval(timer);
        window.removeEventListener('ragents-workspace-fs-uploaded', onUploaded);
      };
    }, [room?.room_id]);

    const retryDistributeOnNode = async (distId: string) => {
      if (!room?.room_id || !distId) return;
      const headers: Record<string, string> = {};
      const tok = localStorage.getItem('ragents_auth_token');
      if (tok) headers['Authorization'] = `Bearer ${tok}`;
      await fetch(
        `/api/v1/ext/workspace_fs/rooms/${encodeURIComponent(room.room_id)}/distribute-retry?dist_id=${encodeURIComponent(distId)}`,
        { method: 'POST', headers }
      );
      window.dispatchEvent(
        new CustomEvent('ragents-workspace-fs-uploaded', {
          detail: { roomId: room.room_id, dist_id: distId },
        })
      );
    };

    const addFilesToPending = (files: File[]) => {
      if (!files || files.length === 0) return;
      const items: PendingAttachmentItem[] = files.map((file) => {
        const isImage = file.type.startsWith('image/');
        const ext = file.name.includes('.')
          ? file.name.slice(file.name.lastIndexOf('.'))
          : isImage
          ? '.png'
          : '.bin';
        const normalizedFile =
          !file.name || file.name === 'image.png'
            ? new File([file], `paste-${Date.now()}${ext}`, { type: file.type })
            : file;
        return {
          id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
          file: normalizedFile,
          previewUrl: isImage ? URL.createObjectURL(normalizedFile) : null,
          isImage,
          status: 'uploading_server',
          totalBytes: normalizedFile.size,
          distributedBytes: 0,
        };
      });
      setPendingAttachments((prev) => [...prev, ...items]);
      items.forEach((item) => {
        startUploadForPendingItem(item);
      });
    };

    const removePendingAttachment = (id: string) => {
      setPendingAttachments((prev) => {
        const target = prev.find((x) => x.id === id);
        if (target?.previewUrl) {
          URL.revokeObjectURL(target.previewUrl);
        }
        return prev.filter((x) => x.id !== id);
      });
    };

    const handlePaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
      const items = e.clipboardData?.items;
      if (!items) return;
      const files: File[] = [];
      for (let i = 0; i < items.length; i += 1) {
        const item = items[i];
        if (item.kind === 'file') {
          const f = item.getAsFile();
          if (f) files.push(f);
        }
      }
      if (files.length > 0) {
        e.preventDefault();
        addFilesToPending(files);
      }
    };

    const handleSend = async () => {
      const trimmed = inputText.trim();
      if ((!trimmed && pendingAttachments.length === 0) || !room || uploadingAttachments) {
        return;
      }

      let attachmentLines: string[] = [];
      if (pendingAttachments.length > 0 && onUploadTempFile) {
        setUploadingAttachments(true);
        try {
          for (const item of pendingAttachments) {
            const uploaded = item.uploaded ?? (await onUploadTempFile(item.file));
            const tagKind = uploaded.is_image || item.isImage ? 'Image' : 'File';
            attachmentLines.push(`[Attached ${tagKind}: ${uploaded.agent_path}]`);
          }
          pendingAttachments.forEach((item) => {
            if (item.previewUrl) URL.revokeObjectURL(item.previewUrl);
          });
          setPendingAttachments([]);
        } catch (_) {
          setUploadingAttachments(false);
          return;
        }
        setUploadingAttachments(false);
      }

      const finalContent = [trimmed, ...attachmentLines].filter(Boolean).join('\n');
      if (!finalContent) return;

      setInputText('');
      if (textareaRef.current) {
        textareaRef.current.style.height = 'auto';
      }
      onSendSubmitted();
      onSendMessage(finalContent, isRealtimeMsg);
    };

    const handleCompositionStart = () => {
      isComposingRef.current = true;
    };

    const handleCompositionEnd = () => {
      isComposingRef.current = false;
      lastCompositionEndTimeRef.current = performance.now();
    };

    const handleKeyUp = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      if (e.key === 'Enter' || !isComposingRef.current) {
        lastCompositionEndTimeRef.current = 0;
      }
    };

    const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      const nativeEvent = e.nativeEvent;
      const justEndedComposition =
        lastCompositionEndTimeRef.current > 0 &&
        performance.now() - lastCompositionEndTimeRef.current < 100;

      if (
        nativeEvent.isComposing ||
        isComposingRef.current ||
        nativeEvent.keyCode === 229 ||
        e.keyCode === 229 ||
        e.key === 'Process' ||
        justEndedComposition
      ) {
        lastCompositionEndTimeRef.current = 0;
        return;
      }

      if (e.key === 'Enter') {
        const isMobileDevice =
          typeof window !== 'undefined' &&
          (window.innerWidth < 768 ||
            Boolean(window.matchMedia?.('(pointer: coarse)').matches));
        if (isMobileDevice) {
          return;
        }
        if (sendShortcutMode === 'enter_send') {
          if (!e.shiftKey) {
            e.preventDefault();
            handleSend();
          }
        } else {
          if (e.shiftKey) {
            e.preventDefault();
            handleSend();
          }
        }
      }
    };

  return {
    inputText,
    setInputText,
    isRealtimeMsg,
    setIsRealtimeMsg,
    mentionBarOpen,
    setMentionBarOpen,
    pendingAttachments,
    uploadingAttachments,
    roomDistributingFiles,
    textareaRef,
    fileInputRef,
    retryDistributeOnNode,
    startUploadForPendingItem,
    addFilesToPending,
    removePendingAttachment,
    handlePaste,
    handleSend,
    handleCompositionStart,
    handleCompositionEnd,
    handleKeyUp,
    handleKeyDown,
  };
}
