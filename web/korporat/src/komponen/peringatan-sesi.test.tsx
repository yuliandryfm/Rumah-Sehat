import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { KUNCI_NIAT } from "../lib/pemulihan/niat.ts";
import { PeringatanSesi } from "./PeringatanSesi.tsx";

const tangkap = vi.hoisted(() => ({ onExpired: undefined as (() => void) | undefined, render: 0 }));
vi.mock("@rs/bff-auth/client", () => ({
  SessionTimeoutWarning: (p: { onExpired?: () => void }) => {
    tangkap.onExpired = p.onExpired;
    tangkap.render += 1;
    return null;
  },
}));

afterEach(() => {
  cleanup();
  window.sessionStorage.clear();
  tangkap.onExpired = undefined;
});

// trace: review keamanan A32-T15 P7 N-1, KEPUTUSAN-1083: sesi berakhir lewat dialog batas sesi menghapus niat pemulihan
describe("PeringatanSesi (dialog batas sesi korporat)", () => {
  test("memasang dialog bersama dengan onExpired; saat sesi berakhir niat dihapus lalu dialihkan ke login", () => {
    window.sessionStorage.setItem(KUNCI_NIAT, "niat");
    const arahkan = vi.fn(() => {
      // Niat sudah terhapus sebelum pengalihan.
      expect(window.sessionStorage.getItem(KUNCI_NIAT)).toBeNull();
    });
    render(<PeringatanSesi arahkan={arahkan} />);
    expect(tangkap.render).toBeGreaterThan(0);
    expect(typeof tangkap.onExpired).toBe("function");
    expect(window.sessionStorage.getItem(KUNCI_NIAT)).toBe("niat");
    tangkap.onExpired?.();
    expect(arahkan).toHaveBeenCalledTimes(1);
    expect(window.sessionStorage.getItem(KUNCI_NIAT)).toBeNull();
  });
});
