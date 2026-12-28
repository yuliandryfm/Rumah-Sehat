import { cleanup, render, screen } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, test } from "vitest";
import { pasangLayar } from "./fokus-panel-uji.ts";
import { MEDIA_PANEL_DI_BAWAH, useFokusPanelDetail } from "./useFokusPanelDetail.ts";

let pulihkan: (() => void) | null = null;
afterEach(() => {
  cleanup();
  pulihkan?.();
  pulihkan = null;
});

function Panel({ kunci, judul = true }: { readonly kunci: string | null; readonly judul?: boolean }) {
  const ref = useFokusPanelDetail(kunci);
  return (
    <>
      <button type="button">Buka</button>
      <section ref={ref} aria-label="Detail uji" className="bo-verif-detail">
        {judul ? <h2>Judul detail</h2> : <p>Detail gagal dimuat</p>}
      </section>
    </>
  );
}

function layar(o: Parameters<typeof pasangLayar>[0]) {
  const l = pasangLayar(o);
  pulihkan = l.pulihkan;
  return l.gulir;
}

// trace: TD-2501 (standar panel detail antrean di ponsel: gulir ke panel dan fokus ke judulnya)
describe("useFokusPanelDetail", () => {
  test("ponsel: setelah isi tiba panel digulir halus ke awal layar dan fokus pindah ke judul h2", () => {
    const gulir = layar({ ponsel: true });
    const { rerender } = render(<Panel kunci={null} />);
    expect(gulir).not.toHaveBeenCalled();
    rerender(<Panel kunci="a" />);
    expect(gulir).toHaveBeenCalledTimes(1);
    expect(gulir).toHaveBeenCalledWith({ block: "start", behavior: "smooth" });
    expect(gulir.mock.contexts[0]).toBe(screen.getByRole("region", { name: "Detail uji" }));
    const judul = screen.getByRole("heading", { level: 2, name: "Judul detail" });
    expect(document.activeElement).toBe(judul);
    expect(judul.getAttribute("tabindex")).toBe("-1");
  });

  test("ponsel dengan prefers-reduced-motion: gulir langsung tanpa animasi", () => {
    const gulir = layar({ ponsel: true, kurangiGerak: true });
    render(<Panel kunci="a" />);
    expect(gulir).toHaveBeenCalledWith({ block: "start", behavior: "auto" });
  });

  test("tanpa judul (galat muat): panel itu sendiri yang menerima fokus", () => {
    layar({ ponsel: true });
    render(<Panel kunci="a" judul={false} />);
    const panel = screen.getByRole("region", { name: "Detail uji" });
    expect(document.activeElement).toBe(panel);
    expect(panel.getAttribute("tabindex")).toBe("-1");
  });

  test("negatif: desktop (panel di samping tabel) tidak menggulir dan tidak memindah fokus", () => {
    const gulir = layar({ ponsel: false });
    render(<Panel kunci="a" />);
    screen.getByRole("button", { name: "Buka" }).focus();
    expect(gulir).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Buka" }));
    expect(screen.getByRole("heading", { level: 2 }).hasAttribute("tabindex")).toBe(false);
  });

  test("negatif: render ulang dengan kunci sama tidak menggulir ulang; kunci baru menggulir lagi", () => {
    const gulir = layar({ ponsel: true });
    const { rerender } = render(<Panel kunci="a" />);
    rerender(<Panel kunci="a" />);
    expect(gulir).toHaveBeenCalledTimes(1);
    rerender(<Panel kunci={null} />);
    rerender(<Panel kunci="b" />);
    expect(gulir).toHaveBeenCalledTimes(2);
  });

  test("negatif: peramban tanpa matchMedia tidak menggulir (perilaku desktop)", () => {
    const gulir = layar({ ponsel: true });
    Reflect.deleteProperty(window, "matchMedia");
    render(<Panel kunci="a" />);
    expect(gulir).not.toHaveBeenCalled();
  });

  test("batas lebar sama dengan media query kisi satu kolom `.bo-verif` di backoffice.css", () => {
    const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../app/backoffice.css"), "utf8");
    const awal = css.indexOf(`@media ${MEDIA_PANEL_DI_BAWAH} {`);
    expect(awal).toBeGreaterThan(-1);
    const blok = css.slice(awal, css.indexOf("\n}\n", awal));
    expect(blok).toMatch(/\.bo-verif,[^{]*\{ grid-template-columns: 1fr; \}/);
    expect(css).toMatch(/\.bo-verif-detail, \.bo-verif > \.bo-panel \{ scroll-margin-top: var\(--s3\); \}/);
  });
});
