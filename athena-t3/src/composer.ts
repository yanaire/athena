import { scopedThreadKey } from "@t3tools/client-runtime/environment";
import type { ScopedThreadRef } from "@t3tools/contracts";

type Composer = (text: string) => boolean;
const composers = new Map<string, Composer>();
export function connectComposer(key: string, insert: Composer) {
  composers.set(key, insert);
  return () => {
    if (composers.get(key) === insert) composers.delete(key);
  };
}
export function draftInChat(ref: ScopedThreadRef, text: string) {
  return composers.get(scopedThreadKey(ref))?.(text) ?? false;
}
