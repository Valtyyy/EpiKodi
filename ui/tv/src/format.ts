import type { PingReply } from "@om/shared";

export function formatPing(reply: PingReply): string {
  return `${reply.message} (${reply.timestamp_ms})`;
}
