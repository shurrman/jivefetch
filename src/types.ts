export type TaskState =
  | "queued"
  | "starting"
  | "downloading"
  | "postprocessing"
  | "pausing"
  | "paused"
  | "stopping"
  | "stopped"
  | "completed"
  | "failed"
  | "interrupted";

export type TaskAction = "pause" | "resume" | "stop";

export interface QueueTask {
  id: string;
  url: string;
  state: TaskState;
  revision: number;
  createdAt: number;
  updatedAt: number;
  progress: number;
  downloadedBytes: number;
  totalBytes: number | null;
  speed: number | null;
  eta: number | null;
  downloadStage: string | null;
  outputPath: string | null;
  outputAvailable: boolean;
  errorCode: string | null;
  attemptCount: number;
}

export interface EngineInfo {
  available: boolean;
  version: string | null;
}

export interface EngineStatus {
  appVersion: string;
  ready: boolean;
  ytDlp: EngineInfo;
  ffmpeg: EngineInfo;
}

export type UpdateComponent = "jiveFetch" | "ytDlp" | "ffmpeg";

export type UpdateState =
  | "checking"
  | "current"
  | "available"
  | "updating"
  | "updated"
  | "unavailable"
  | "error";

export interface ComponentUpdate {
  component: UpdateComponent;
  state: UpdateState;
  currentVersion: string | null;
  latestVersion: string | null;
  provider: string | null;
  canAutoUpdate: boolean;
  errorCode: string | null;
}

export interface UpdateStatus {
  app: ComponentUpdate;
  ytDlp: ComponentUpdate;
  ffmpeg: ComponentUpdate;
}

export interface AppSettings {
  concurrency: number;
  speedLimitBytesPerSecond: number | null;
  browserForCookies: string | null;
  outputDirectory: string;
}

export interface MediaFormat {
  selector: string;
  formatId: string;
  width: number | null;
  height: number | null;
  fps: number | null;
  videoCodec: string | null;
  extension: string | null;
  bitrateKbps: number | null;
  fileSize: number | null;
  hasAudio: boolean;
}

export interface MediaProbe {
  title: string;
  duration: number | null;
  formats: MediaFormat[];
}

export type Theme = "system" | "light" | "dark";
