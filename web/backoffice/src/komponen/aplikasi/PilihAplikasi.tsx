"use client";

import { Icon } from "@rs/ui";
import Link from "next/link";
import { APLIKASI, jumlahMenuAplikasi, pathAplikasi, type ItemNav, type KodeAplikasi } from "../../lib/navigasi.ts";
import { Halaman } from "../Halaman.tsx";
import { useAntrean, type DataAntrean } from "../PenyediaAntrean.tsx";

/**
 * Jumlah menunggu per aplikasi dari angka antrean kerangka (sama dengan angka di tab): Aplikasi Pasien = verifikasi
 * identitas; Web Korporat = verifikasi perusahaan + pemulihan akses; Umum = Persetujuan Keuangan; Portal Rekanan = rekanan
 * berintegrasi Terganggu (US-1405 AC2). `null` = tanpa angka.
 */
export function menungguAplikasi(kode: KodeAplikasi, d: DataAntrean): number | null {
  const n = (r: { readonly items: readonly unknown[]; readonly total?: number } | null | undefined) => (r === null || r === undefined ? 0 : (r.total ?? r.items.length));
  let total = 0;
  if (kode === "patient_app") total = n(d.identitas);
  else if (kode === "corporate_web") total = n(d.perusahaan) + n(d.pemulihan);
  else if (kode === "general") total = d.persetujuanRingkas?.total ?? d.persetujuan?.length ?? 0;
  else if (kode === "partner_portal") total = d.integrasi?.total ?? 0;
  return total === 0 ? null : total;
}

export interface PilihAplikasiProps {
  readonly aplikasi: readonly KodeAplikasi[];
  readonly subPeran: readonly string[];
  /** Hanya untuk test. */
  readonly daftarMenu?: readonly ItemNav[];
}

/**
 * Halaman "Pilih aplikasi" (CR-063): kartu hanya untuk aplikasi Back Office yang dipegang admin, dengan deskripsi,
 * jumlah menu untuk sub-perannya, dan jumlah menunggu bila ada antrean. Aplikasi tanpa menu untuk sub-peran tetap
 * tampil (akses diberikan Super Admin) tetapi tidak dapat dibuka, dengan keterangan.
 */
export function PilihAplikasi({ aplikasi, subPeran, daftarMenu }: PilihAplikasiProps) {
  const { data } = useAntrean();
  const kartu = APLIKASI.filter((a) => aplikasi.includes(a.kode));
  return (
    <Halaman
      judul="Pilih aplikasi"
      bantu={
        kartu.length === 0
          ? "Akun Anda belum memiliki akses ke aplikasi Back Office mana pun."
          : "Back Office mengelola beberapa aplikasi Ruang Sehat. Pilih aplikasi yang ingin Anda kelola; Anda dapat berpindah kapan saja dari pita atas."
      }
      lembar="polos"
    >
      {kartu.length === 0 ? (
        <section className="bo-kartu bo-app-kosong">
          <span className="bo-tanpa-akses__ikon" aria-hidden="true">
            <Icon name="shield" size={24} />
          </span>
          <h2>Belum ada aplikasi</h2>
          <p>Akses aplikasi diatur Super Admin di Kelola admin. Hubungi Super Admin untuk mendapatkan akses.</p>
        </section>
      ) : (
        <ul className="bo-app-grid" aria-label="Aplikasi Anda">
          {kartu.map((a) => {
            const menu = jumlahMenuAplikasi(subPeran, a.kode, daftarMenu);
            const tunggu = menungguAplikasi(a.kode, data);
            const isi = (
              <>
                <span className="bo-app-kartu__kepala">
                  <span className="bo-q__ik" aria-hidden="true">
                    <Icon name={a.ikon} size={20} />
                  </span>
                  {tunggu === null ? null : <span className="bo-app-kartu__tunggu">{String(tunggu)} menunggu</span>}
                </span>
                <h2 className="bo-app-kartu__nama">{a.nama}</h2>
                <p className="bo-app-kartu__deskripsi">{a.deskripsi}</p>
                <span className="bo-app-kartu__kaki">
                  <span>{menu === 0 ? "Belum ada menu untuk sub-peran Anda" : `${String(menu)} menu`}</span>
                  {menu === 0 ? null : <Icon name="arrow_forward" size={18} />}
                </span>
              </>
            );
            return (
              <li key={a.kode}>
                {menu === 0 ? (
                  <div className="bo-kartu bo-app-kartu bo-app-kartu--redup">{isi}</div>
                ) : (
                  <Link className="bo-kartu bo-app-kartu" href={pathAplikasi(a.kode)} prefetch={false}>
                    {isi}
                  </Link>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </Halaman>
  );
}
