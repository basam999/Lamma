import { mount } from "svelte";
import { invoke } from "@tauri-apps/api/core";
import Lamma from "./Lamma.svelte";
import "./lamma.css";

async function openWindow() {
  if (!localStorage.getItem("language")) {
    const initial = await invoke<string>("install_language").catch(() => "ar");
    localStorage.setItem("language", initial);
  }
  mount(Lamma, { target: document.getElementById("app")! });
}
void openWindow();
