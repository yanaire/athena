import type { AssetResource, ScopedThreadRef } from "@t3tools/contracts";
import { useGT } from "gt-react";
import { BookPlus, Box, ChartNoAxesCombined } from "lucide-react";
import { useState } from "react";
import { useAssetUrlRefresh } from "~/assets/assetUrls";
import { useRightPanelStore } from "~/rightPanelStore";
import { FileSurfaceAction } from "../files/fileSurfaceChrome";
import { readBoundedDocument } from "../files/readBoundedDocument";
import { toastManager } from "../ui/toast";
import { kindFor, fileLimit, putFile, scopeFor, selectItem } from "./library";

export function ResearchFileAction({
  threadRef,
  projectId,
  name,
  resource,
}: {
  threadRef: ScopedThreadRef;
  projectId: string | undefined;
  name: string;
  resource: AssetResource;
}) {
  const [pending, setPending] = useState(false);
  const gt = useGT();
  const getUrl = useAssetUrlRefresh(threadRef.environmentId, resource);
  const kind = kindFor(name);
  if (!kind) return null;
  const label =
    kind === "papers"
      ? gt`Save to bookshelf`
      : kind === "models"
        ? gt`View in 3D`
        : gt`Plot experiment`;
  const Icon = kind === "papers" ? BookPlus : kind === "models" ? Box : ChartNoAxesCombined;
  const open = async () => {
    setPending(true);
    try {
      const url = await getUrl();
      if (!url) throw new Error("unavailable");
      const bytes = await readBoundedDocument(url, AbortSignal.timeout(45000), fileLimit(kind), {
        cache: "no-store",
      });
      const scope = scopeFor(threadRef, projectId);
      const item = await putFile(scope, new File([bytes], name), { addedFrom: threadRef.threadId });
      selectItem(threadRef, scope, { kind, id: item.id });
      useRightPanelStore.getState().open(threadRef, "athena");
    } catch {
      toastManager.add({
        type: "error",
        title: gt`Cannot open research file. Check the format, size and connection.`,
      });
    } finally {
      setPending(false);
    }
  };
  return (
    <FileSurfaceAction label={label} disabled={pending} onPress={() => void open()}>
      <Icon className="size-3.5" />
    </FileSurfaceAction>
  );
}
