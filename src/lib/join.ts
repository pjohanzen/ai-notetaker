import type { JoinService } from "../types/ipc";

const JOIN_SERVICE_LABELS: Record<JoinService, string> = {
  zoom: "Zoom",
  google_meet: "Google Meet",
  teams: "Microsoft Teams",
  webex: "Webex",
};

export function joinTitle(service: JoinService): string {
  return `Starts recording, then opens ${JOIN_SERVICE_LABELS[service]}`;
}
