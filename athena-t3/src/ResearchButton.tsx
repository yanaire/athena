import { useWatchOutputs } from "./outputs";
import type { ScopedThreadRef } from "@t3tools/contracts";
import { useGT } from "gt-react";
import { FlaskConical } from "lucide-react";
import { selectActiveRightPanel, useRightPanelStore } from "~/rightPanelStore";
import { Button } from "../ui/button";

export function ResearchButton({
  threadRef,
  project,
  running,
  waiting,
}: {
  threadRef: ScopedThreadRef;
  project: string | undefined;
  running: boolean;
  waiting: boolean;
}) {
  const gt = useGT();
  const active = useRightPanelStore(
    (state) => selectActiveRightPanel(state.byThreadKey, threadRef) === "athena",
  );
  useWatchOutputs(threadRef, project, running, active, waiting);
  const title = gt`Outputs`;
  return (
    <Button
      variant={active ? "secondary" : "ghost"}
      aria-pressed={active}
      size="compact"
      aria-label={title}
      title={title}
      onClick={() => useRightPanelStore.getState().toggle(threadRef, "athena")}
    >
      <FlaskConical />
      <span className="hidden lg:inline">{title}</span>
    </Button>
  );
}
