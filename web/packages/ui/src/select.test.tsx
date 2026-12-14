import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { Select } from "./index.ts";

afterEach(cleanup);

const OPSI = [
  { value: "", label: "Pilih bulan" },
  { value: "1", label: "Januari" },
  { value: "2", label: "Februari" },
];

describe("Select", () => {
  test("combobox: buka lewat klik, pilih opsi memanggil onChange dan menutup", () => {
    const ubah = vi.fn();
    render(<Select aria-label="Bulan" options={OPSI} value="" onChange={ubah} />);
    const kotak = screen.getByRole("combobox", { name: "Bulan" });
    expect(kotak.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(kotak);
    expect(kotak.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(screen.getByRole("option", { name: "Februari" }));
    expect(ubah).toHaveBeenCalledWith("2");
    expect(kotak.getAttribute("aria-expanded")).toBe("false");
  });

  test("papan ketik: ArrowDown membuka, Enter memilih opsi aktif", () => {
    const ubah = vi.fn();
    render(<Select aria-label="Bulan" options={OPSI} value="" onChange={ubah} />);
    const kotak = screen.getByRole("combobox");
    fireEvent.keyDown(kotak, { key: "ArrowDown" });
    fireEvent.keyDown(kotak, { key: "ArrowDown" });
    fireEvent.keyDown(kotak, { key: "Enter" });
    expect(ubah).toHaveBeenCalledWith("1");
  });

  test("formulir: name menghasilkan input tersembunyi bernilai terpilih; required dan galat dipetakan ke ARIA", () => {
    const { container } = render(
      <>
        <Select id="b" name="birth_month" required aria-invalid aria-describedby="g" options={OPSI} value="2" onChange={() => undefined} />
        <p id="g">Pilih bulan lahir.</p>
      </>,
    );
    expect(container.querySelector<HTMLInputElement>('input[type="hidden"][name="birth_month"]')?.value).toBe("2");
    const kotak = screen.getByRole("combobox");
    expect(kotak.getAttribute("aria-required")).toBe("true");
    expect(kotak.getAttribute("aria-invalid")).toBe("true");
    expect(kotak.getAttribute("aria-describedby")).toBe("g");
    expect(kotak.textContent).toBe("Februari");
  });

  test("tanpa name tidak ada input tersembunyi", () => {
    const { container } = render(<Select aria-label="X" options={OPSI} value="" onChange={() => undefined} />);
    expect(container.querySelector("input")).toBeNull();
  });
});
