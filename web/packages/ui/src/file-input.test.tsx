import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { FileInput, formatUkuranBerkas } from "./index.ts";

afterEach(cleanup);

function tombolTiruan(wadah: HTMLElement): Element {
  const t = wadah.querySelector(".rs-file__tombol");
  if (t === null) throw new Error("tombol tiruan tidak ada");
  return t;
}

const png = (byte = 2048) => new File([new Uint8Array(byte)], "bukti-transfer.png", { type: "image/png" });

function Isian({ awal = null, nonaktif = false, galat = false }: { awal?: File | null; nonaktif?: boolean; galat?: boolean }) {
  const [berkas, setBerkas] = useState<File | null>(awal);
  return (
    <div>
      <label htmlFor="bukti">Berkas bukti</label>
      <FileInput
        id="bukti"
        file={berkas}
        onFileChange={setBerkas}
        accept="application/pdf,image/png"
        aria-describedby="bukti-hint"
        disabled={nonaktif}
        invalid={galat}
      />
      <p id="bukti-hint">PDF atau PNG.</p>
    </div>
  );
}

describe("FileInput", () => {
  test("tanpa tombol bawaan peramban: tombol berbahasa Indonesia dan keterangan belum ada berkas", () => {
    const { container } = render(<Isian />);
    const input = screen.getByLabelText<HTMLInputElement>("Berkas bukti");
    expect(input.type).toBe("file");
    expect(input.accept).toBe("application/pdf,image/png");
    expect(input.className).toBe("rs-file__input");
    expect(container.querySelector(".rs-file__tombol")?.textContent).toBe("Pilih berkas");
    expect(container.querySelector(".rs-file__tombol")?.getAttribute("aria-hidden")).toBe("true");
    expect(screen.getByText("Belum ada berkas dipilih")).toBeTruthy();
    // Keterangan pemanggil tetap terhubung, ditambah status berkas.
    const ids = (input.getAttribute("aria-describedby") ?? "").split(" ");
    expect(ids[0]).toBe("bukti-hint");
    expect(document.getElementById(ids[1] ?? "")?.textContent).toBe("Belum ada berkas dipilih");
    expect(screen.queryByRole("button", { name: /Hapus berkas/ })).toBeNull();
  });

  test("memilih berkas menampilkan nama dan ukuran; Hapus mengosongkan dan mengembalikan fokus ke input", () => {
    const ubah = vi.fn();
    function Terpantau() {
      const [berkas, setBerkas] = useState<File | null>(null);
      return (
        <>
          <label htmlFor="x">Dokumen</label>
          <FileInput
            id="x"
            file={berkas}
            onFileChange={(f) => {
              ubah(f);
              setBerkas(f);
            }}
          />
        </>
      );
    }
    const { container } = render(<Terpantau />);
    const input = screen.getByLabelText<HTMLInputElement>("Dokumen");
    const f = png();
    fireEvent.change(input, { target: { files: [f] } });
    expect(ubah).toHaveBeenLastCalledWith(f);
    expect(screen.getByText("bukti-transfer.png")).toBeTruthy();
    expect(screen.getByText("2 KB")).toBeTruthy();
    expect(container.querySelector(".rs-file__tombol")?.textContent).toBe("Ganti berkas");
    expect(container.querySelector(".rs-file")?.getAttribute("data-terisi")).toBe("ya");
    fireEvent.click(screen.getByRole("button", { name: "Hapus berkas bukti-transfer.png" }));
    expect(ubah).toHaveBeenLastCalledWith(null);
    expect(screen.getByText("Belum ada berkas dipilih")).toBeTruthy();
    expect(document.activeElement).toBe(input);
  });

  test("klik tombol tiruan membuka pemilih berkas lewat input asli", () => {
    const { container } = render(<Isian />);
    const input = screen.getByLabelText<HTMLInputElement>("Berkas bukti");
    const klik = vi.spyOn(input, "click");
    fireEvent.click(tombolTiruan(container));
    expect(klik).toHaveBeenCalledTimes(1);
  });

  test("nonaktif: input nonaktif, klik tombol tiruan tidak membuka pemilih, tanpa tombol Hapus", () => {
    const { container } = render(<Isian awal={png()} nonaktif />);
    const input = screen.getByLabelText<HTMLInputElement>("Berkas bukti");
    expect(input.disabled).toBe(true);
    const klik = vi.spyOn(input, "click");
    fireEvent.click(tombolTiruan(container));
    expect(klik).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: /Hapus berkas/ })).toBeNull();
    expect(container.querySelector(".rs-file")?.getAttribute("data-nonaktif")).toBe("ya");
  });

  test("galat ditandai di input (aria-invalid) dan di bingkai", () => {
    const { container } = render(<Isian galat />);
    expect(screen.getByLabelText("Berkas bukti").getAttribute("aria-invalid")).toBe("true");
    expect(container.querySelector(".rs-file")?.getAttribute("data-galat")).toBe("ya");
    cleanup();
    render(<Isian />);
    expect(screen.getByLabelText("Berkas bukti").getAttribute("aria-invalid")).toBeNull();
  });

  test("memilih ulang berkas yang sama tetap memicu perubahan (nilai input dikosongkan)", () => {
    const ubah = vi.fn();
    render(
      <>
        <label htmlFor="y">Dokumen</label>
        <FileInput id="y" file={null} onFileChange={ubah} />
      </>,
    );
    const input = screen.getByLabelText<HTMLInputElement>("Dokumen");
    const f = png();
    fireEvent.change(input, { target: { files: [f] } });
    expect(input.value).toBe("");
    fireEvent.change(input, { target: { files: [f] } });
    expect(ubah).toHaveBeenCalledTimes(2);
  });

  test("format ukuran berkas", () => {
    expect(formatUkuranBerkas(0)).toBe("0 B");
    expect(formatUkuranBerkas(1023)).toBe("1023 B");
    expect(formatUkuranBerkas(1024)).toBe("1 KB");
    expect(formatUkuranBerkas(1500)).toBe("1 KB");
    expect(formatUkuranBerkas(5 * 1024 * 1024)).toBe("5,0 MB");
    expect(formatUkuranBerkas(10 * 1024 * 1024 - 1)).toBe("10,0 MB");
  });
});
