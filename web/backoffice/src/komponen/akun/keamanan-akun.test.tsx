// US-103 AC6 realm `admin` (F1-T79): halaman Keamanan akun dan tautan dari avatar di pita. trace: US-103 AC6
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test } from "vitest";
import { KeamananAkun, TAUTAN_UBAH_PASSWORD, hasilDariQuery } from "./KeamananAkun.tsx";

afterEach(() => {
  cleanup();
});

const PROFIL = { email: "admin.uji@contoh.id", subPeran: ["Super Admin", "Auditor"], aplikasi: ["general"] as const };

describe("KeamananAkun (trace: US-103 AC6, KEPUTUSAN-630)", () => {
  test("tombol Ubah password = tautan BFF action=update-password kembali ke /keamanan-akun; data akun tampil", () => {
    render(<KeamananAkun profil={PROFIL} hasil={null} />);
    expect(screen.getByRole("heading", { level: 1, name: "Keamanan akun" })).toBeTruthy();
    const tautan = screen.getByRole("link", { name: "Ubah password" });
    expect(tautan.getAttribute("href")).toBe("/auth/login?action=update-password&return_to=%2Fkeamanan-akun");
    expect(TAUTAN_UBAH_PASSWORD).toContain("action=update-password");
    expect(screen.getByText("admin.uji@contoh.id")).toBeTruthy();
    expect(screen.getByText("Super Admin, Auditor")).toBeTruthy();
    // Langkah menyebut autentikasi ulang dan pilihan keluar dari perangkat lain (AC6 butir 1, 2, 4).
    expect(screen.getByText(/password saat ini dan kode dari aplikasi autentikator/)).toBeTruthy();
    expect(screen.getByText("Keluar dari perangkat lain")).toBeTruthy();
    expect(screen.queryByRole("status")).toBeNull();
  });

  test.each([
    ["success", "Password berhasil diubah"],
    ["cancelled", "Ubah password dibatalkan"],
    ["error", "Password belum dapat diubah"],
  ] as const)("hasil %s → pesan status %s", (hasil, judul) => {
    render(<KeamananAkun profil={PROFIL} hasil={hasil} />);
    expect(screen.getByRole("status").textContent).toContain(judul);
  });

  test("profil tidak tersedia → bagian Akun disembunyikan, tombol tetap ada", () => {
    render(<KeamananAkun profil={null} hasil={null} />);
    expect(screen.queryByRole("heading", { name: "Akun" })).toBeNull();
    expect(screen.getByRole("link", { name: "Ubah password" })).toBeTruthy();
  });

  test.each([
    [undefined, null],
    ["success", "success"],
    ["cancelled", "cancelled"],
    ["error", "error"],
    ["SUCCESS", null],
    ["", null],
    [["success", "success"], null],
    ["<script>", null],
  ] as const)("NEGATIF query account_action %j → %j (hanya tiga nilai)", (nilai, harap) => {
    expect(hasilDariQuery(nilai as string | string[] | undefined)).toBe(harap);
  });
});
