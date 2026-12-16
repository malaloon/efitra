import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";

/** The backend's progress ("chat-status") and the reply as it's written
    ("chat-token"). Pieces are taken only while `acceptTokensRef` is on:
    after Stop the backend may still be writing, and its late pieces must
    not show up (or leak into the next reply). */
export function useChatEvents() {
  const [status, setStatus] = useState("");
  const [streamedText, setStreamedText] = useState("");
  const acceptTokensRef = useRef(false);

  useEffect(() => {
    const unlisten = listen<string>("chat-status", (event) => {
      setStatus(event.payload);
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, []);

  useEffect(() => {
    const unlisten = listen<string>("chat-token", (event) => {
      if (!acceptTokensRef.current) return;
      setStreamedText((prev) => prev + event.payload);
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, []);

  return { status, setStatus, streamedText, setStreamedText, acceptTokensRef };
}
