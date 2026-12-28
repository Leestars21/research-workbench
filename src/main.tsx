import React from "react";
import { createRoot } from "react-dom/client";
import App from "./app/App";
import NoteReaderWindow from "./features/notes/NoteReaderWindow";
import "./style.css";
import "katex/dist/katex.min.css";
import "./appearance.css";
createRoot(document.getElementById("root")!).render(new URLSearchParams(location.search).get("view") === "note-reader" ? <NoteReaderWindow /> : <App />);
