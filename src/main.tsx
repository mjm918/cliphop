import React from "react";
import ReactDOM from "react-dom/client";
import { currentView, guessOs, isPreview } from "./bridge";
import { Hud } from "./Hud";
import { MainWindow } from "./MainWindow";
import { Popover } from "./Popover";
import "./styles.css";

const view = currentView();
document.documentElement.dataset.view = view;
document.documentElement.dataset.os = guessOs();
if (isPreview) document.documentElement.dataset.preview = "1";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {view === "popover" ? <Popover /> : view === "hud" ? <Hud /> : <MainWindow />}
  </React.StrictMode>,
);
