import type { WorkspaceId } from './identifiers';

export type ParticipationMode = 'co_create' | 'lead' | 'focus';

export type WakePolicy = 'on_demand' | 'lru_evict' | 'queue' | 'reject_when_full';

export type VoiceAnnouncePolicy = 'muted' | 'red_only' | 'red_and_watched' | 'studio_all';

export type TtsProvider = 'winrt' | 'http';

export type AsrProvider = 'none' | 'http';

export interface TtsHttpConfig {
  readonly endpoint_url: string;
  readonly voice_id: string | null;
  readonly api_key_env: string | null;
}

export interface AsrHttpConfig {
  readonly endpoint_url: string;
  readonly model: string | null;
  readonly api_key_env: string | null;
}

export interface VoiceConfig {
  readonly enabled: boolean;
  readonly announce_policy: VoiceAnnouncePolicy;
  readonly tts_provider: TtsProvider;
  readonly tts_http: TtsHttpConfig | null;
  readonly asr_provider: AsrProvider;
  readonly asr_http: AsrHttpConfig | null;
  readonly ptt_hotkey: string;
}

export interface WorkspaceSummary {
  readonly id: WorkspaceId;
  readonly name: string;
  readonly repo_root: string;
  readonly branch: string;
  readonly participation_mode: ParticipationMode;
  /** How much of the project's code the BOSS says they know, 0 to 100; null when not said. */
  readonly boss_familiarity: number | null;
  readonly emergency_brake_active: boolean;
  readonly emergency_brake_reason: string | null;
  readonly max_active_agents: number;
  readonly active_agent_count: number;
  readonly wake_policy: WakePolicy;
  readonly pending_boss_decisions: number;
  readonly voice_config: VoiceConfig;
}
