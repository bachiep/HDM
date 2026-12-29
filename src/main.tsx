import React from "react";
import ReactDOM from "react-dom/client";
import "./styles/tokens.css";
import "./styles/app.css";
import "./styles/idm.css";

const App = React.lazy(() => import("./App"));
const StandaloneConfirmWindow = React.lazy(() =>
  import("./components/StandaloneConfirmWindow").then((m) => ({
    default: m.StandaloneConfirmWindow,
  }))
);
const StandaloneProgressWindow = React.lazy(() =>
  import("./components/StandaloneProgressWindow").then((m) => ({
    default: m.StandaloneProgressWindow,
  }))
);
const DropTargetWindow = React.lazy(() =>
  import("./components/DropTargetWindow").then((m) => ({
    default: m.DropTargetWindow,
  }))
);

function renderRoot(): React.ReactNode {
  const params = new URLSearchParams(window.location.search);
  const windowKind = params.get("window");

  if (windowKind === "confirm-pool") {
    return <StandaloneConfirmWindow promptId="" isPoolMode />;
  }

  if (windowKind === "confirm") {
    const promptId = params.get("promptId") ?? "";
    return <StandaloneConfirmWindow promptId={promptId} />;
  }

  if (windowKind === "progress-pool") {
    return <StandaloneProgressWindow downloadId="" isPoolMode />;
  }

  if (windowKind === "progress") {
    const id = params.get("id") ?? "";
    return <StandaloneProgressWindow downloadId={id} />;
  }

  if (windowKind === "droptarget") {
    return <DropTargetWindow />;
  }

  return <App />;
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <React.Suspense fallback={null}>{renderRoot()}</React.Suspense>
  </React.StrictMode>
);
