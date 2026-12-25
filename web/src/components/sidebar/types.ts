import React, { useState, useMemo, useEffect } from 'react';
import {
  PanelLeftClose,
  SquarePen,
  Hash,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Settings,
  Sun,
  Moon,
  FolderGit2,
  Globe,
  Plus,
  MoreHorizontal,
  KeyRound,
  LogOut,
  Trash2,
  Bot,
  Lock,
  Unlock,
  MessageSquare,
  MessageSquarePlus,
  RefreshCw,
} from 'lucide-react';
import {
  RoomListItem,
  RoomAgent,
  ClusterNode,
  CreateRoomPreset,
  ChatPrincipal,
  UiContribution,
} from '../../types';
import {
  getAgentDisplayName,
  formatLockCountdown,
} from '../../utils/agentDisplay';

export interface SidebarProps {
  collapsed: boolean;
  onToggleCollapse: () => void;
  rooms: RoomListItem[];
  roomsLoading?: boolean;
  onRefreshRooms?: () => void;
  globalAgents: RoomAgent[];
  clusterNodes: ClusterNode[];
  currentRoomId: string | null;
  inspectedAgentId?: string | null;
  onSelectRoom: (roomId: string) => void;
  onSelectGlobalAgent: (agentId: string) => void;
  onReleaseAgentLock: (agentId: string) => void;
  onCreatePrivateRoom?: (agentId: string) => void;
  creatingPrivateRoomAgentId?: string | null;
  onOpenCreateRoom: (preset?: CreateRoomPreset) => void;
  onOpenManagerSettings: () => void;
  onDeleteNode?: (nodeId: string) => void;
  deletingNodeId?: string | null;
  principal?: ChatPrincipal | null;
  authRequired?: boolean;
  footerContributions?: UiContribution[];
  onOpenExtensionModal?: (contrib: UiContribution) => void;
  onLogout?: () => void;
  theme: 'light' | 'dark';
  onToggleTheme: () => void;
}

export interface RoomGroup {
  key: string;
  isFloating: boolean;
  nodeId: string | null;
  workspacePath: string | null;
  folderName: string;
  parentPath: string | null;
  displayTitle: string;
  displaySubPath: string | null;
  isOnline: boolean;
  latestTimestamp: number;
  rooms: RoomListItem[];
}

export function splitWorkspaceFolder(normPath: string): {
  folderName: string;
  parentPath: string | null;
} {
  if (!normPath || normPath === '/') {
    return { folderName: '/', parentPath: null };
  }
  const idx = normPath.lastIndexOf('/');
  if (idx <= 0) {
    return {
      folderName: idx === 0 ? normPath.slice(1) || '/' : normPath,
      parentPath: idx === 0 ? '/' : null,
    };
  }
  return {
    folderName: normPath.slice(idx + 1) || normPath,
    parentPath: normPath.slice(0, idx) || '/',
  };
}

export const MAX_VISIBLE_ROOMS_PER_GROUP = 5;

export function normalizeGroupWorkspacePath(rawPath: string): string {
  const trimmed = rawPath.trim().replace(/\/+$/, '') || '/';
  const autoRoomMatch = /^(.+)\/chatroom-room_[0-9a-f-]+$/i.exec(trimmed);
  if (autoRoomMatch) {
    const parent = autoRoomMatch[1] || '/';
    return parent === '/private/tmp' ? '/tmp' : parent;
  }
  return trimmed === '/private/tmp' ? '/tmp' : trimmed;
}

export function getRoomTimestamp(item: RoomListItem): number {
  const raw =
    item.last_message?.created_at ||
    item.room.updated_at ||
    item.room.created_at ||
    '';
  const parsed = Date.parse(raw);
  return Number.isNaN(parsed) ? 0 : parsed;
}

