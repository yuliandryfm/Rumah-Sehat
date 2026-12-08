"use client";

import { Alert, Badge, Button, Skeleton, TextField } from "@rs/ui";
import { useCallback, useEffect, useMemo, useState, type SyntheticEvent } from "react";
import { KODE_CSRF_DITOLAK, PESAN_MASTER_HANYA_SUPER_ADMIN, buatKlienKatalog, type Gagal, type KlienKatalog } from "../../lib/katalog/klien.ts";
import {
  DESKRIPSI_MAKS,
  KODE_MAKS,
  LABEL_BUKAN_PAKET,
  LABEL_JENIS_PAKET,
  NAMA_MAKS,
  URUTAN_JENIS_PAKET,
  kodeTampakValid,
  labelJenisPaket,
  labelPerlakuanPpn,
  type JenisLayanan,
  type JenisPaket,
} from "../../lib/katalog/model.ts";
import { DialogAlasan } from "../cms/DialogAlasan.tsx";
import { Halaman } from "../Halaman.tsx";

export interface PanelMasterLayananProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienKatalog;
}

interface Isian {
  kode: string;
  nama: string;
  deskripsi: string;
  jenis: JenisPaket | "";
}

const KOSONG: Isian = { kode: "", nama: "", deskripsi: "", jenis: "" };

/**
 * Master jenis layanan Ruang Sehat (CR-023, CR-047 C8): daftar, tambah, ubah, dan hapus dengan alasan. Jenis
 * layanan bertanda paket korporat tampil di katalog HR. Hanya Super Admin yang menulis master (KEPUTUSAN-577); admin
 * lain dapat melihat daftar, dan penolakan server (403) ditampilkan sebagai pesan jelas. Otorisasi tetap di API.
 */
export function PanelMasterLayanan({ csrfToken, klien }: PanelMasterLayananProps) {
  const api = useMemo(() => klien ?? buatKlienKatalog(csrfToken), [klien, csrfToken]);
  const [daftar, setDaftar] = useState<readonly JenisLayanan[] | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [isian, setIsian] = useState<Isian>(KOSONG);
  const [ubahId, setUbahId] = useState<string | null>(null);
  const [galatIsian, setGalatIsian] = useState<Partial<Record<keyof Isian, string>>>({});
  const [sibuk, setSibuk] = useState(false);
  const [hapus, setHapus] = useState<JenisLayanan | null>(null);

  const muat = useCallback(async () => {
    const h = await api.daftarJenis();
    if (h.ok) {
      setDaftar(h.data);
      setGalatMuat(null);
    } else {
      setGalatMuat(h);
    }
  }, [api]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const mulaiUbah = (j: JenisLayanan) => {
    setUbahId(j.service_type_id);
    setIsian({ kode: j.code, nama: j.name, deskripsi: j.description ?? "", jenis: j.package_kind ?? "" });
    setGalatIsian({});
    setGalatAksi(null);
    setInfo(null);
  };
  const batalUbah = () => {
    setUbahId(null);
    setIsian(KOSONG);
    setGalatIsian({});
  };

  const kirim = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (sibuk) return;
    const g: Partial<Record<keyof Isian, string>> = {};
    if (ubahId === null && !kodeTampakValid(isian.kode.trim())) {
      g.kode = "Kode: huruf kecil, angka, dan garis bawah, diawali huruf (paling banyak 4 angka), misalnya mcu_dasar.";
    }
    if (isian.nama.trim() === "") g.nama = "Nama wajib diisi.";
    setGalatIsian(g);
    if (Object.keys(g).length > 0) return;
    setSibuk(true);
    setGalatAksi(null);
    setInfo(null);
    const nilai = {
      name: isian.nama,
      description: isian.deskripsi,
      package_kind: isian.jenis === "" ? null : isian.jenis,
    };
    const h = ubahId === null ? await api.buatJenis(isian.kode, nilai) : await api.ubahJenis(ubahId, nilai);
    setSibuk(false);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    setInfo(ubahId === null ? "Jenis layanan ditambahkan." : "Jenis layanan diperbarui.");
    batalUbah();
    await muat();
  };

  const hapusSekarang = async (alasan: string) => {
    if (hapus === null) return;
    setSibuk(true);
    const h = await api.hapusJenis(hapus.service_type_id, alasan);
    setSibuk(false);
    setHapus(null);
    if (!h.ok) {
      setGalatAksi(h);
      return;
    }
    setInfo("Jenis layanan dihapus. Layanan rekanan atas jenis ini tidak lagi tampil di katalog.");
    await muat();
  };

  const belumDiizinkan = galatAksi?.status === 403 && galatAksi.kode !== KODE_CSRF_DITOLAK;

  return (
    <Halaman
      judul="Master jenis layanan"
      bantu={
        <>
          Daftar jenis layanan milik Ruang Sehat. Rekanan memilih dari daftar ini; jenis yang ditandai paket korporat
          tampil di katalog HR perusahaan. Tanda PPN (kena atau bebas) diatur Keuangan; jenis layanan yang belum ditandai
          belum dapat dipesan.
        </>
      }
    >

      {info === null ? null : <Alert variant="success" title="Berhasil">{info}</Alert>}
      {galatMuat === null ? null : <Alert variant="danger" title="Daftar tidak dapat dimuat">{galatMuat.pesan}</Alert>}
      {galatAksi === null ? null : (
        <Alert variant={belumDiizinkan ? "warning" : "danger"} title={belumDiizinkan ? "Belum diizinkan" : "Tidak dapat disimpan"}>
          {belumDiizinkan ? PESAN_MASTER_HANYA_SUPER_ADMIN : galatAksi.pesan}
        </Alert>
      )}

      <form className="bo-form" aria-labelledby="judul-form-jenis" noValidate onSubmit={(e) => void kirim(e)}>
        <h2 id="judul-form-jenis">{ubahId === null ? "Tambah jenis layanan" : "Ubah jenis layanan"}</h2>
        <TextField
          label="Kode"
          name="kode"
          autoComplete="off"
          maxLength={KODE_MAKS}
          required
          disabled={ubahId !== null}
          value={isian.kode}
          hint="Dipakai sistem dan tidak dapat diubah. Huruf kecil, angka, dan garis bawah."
          {...(galatIsian.kode === undefined ? {} : { error: galatIsian.kode })}
          onChange={(e) => {
            setIsian({ ...isian, kode: e.target.value });
          }}
        />
        <TextField
          label="Nama"
          name="nama"
          autoComplete="off"
          maxLength={NAMA_MAKS}
          required
          value={isian.nama}
          {...(galatIsian.nama === undefined ? {} : { error: galatIsian.nama })}
          onChange={(e) => {
            setIsian({ ...isian, nama: e.target.value });
          }}
        />
        <TextField
          label="Isi paket (deskripsi)"
          name="deskripsi"
          autoComplete="off"
          maxLength={DESKRIPSI_MAKS}
          value={isian.deskripsi}
          onChange={(e) => {
            setIsian({ ...isian, deskripsi: e.target.value });
          }}
        />
        <div className="rs-field">
          <label className="rs-field__label" htmlFor="jenis-paket">
            Jenis paket korporat
          </label>
          <select
            id="jenis-paket"
            className="rs-field__input"
            value={isian.jenis}
            onChange={(e) => {
              setIsian({ ...isian, jenis: e.target.value as JenisPaket | "" });
            }}
          >
            <option value="">{LABEL_BUKAN_PAKET}</option>
            {URUTAN_JENIS_PAKET.map((k) => (
              <option key={k} value={k}>
                {LABEL_JENIS_PAKET[k]}
              </option>
            ))}
          </select>
        </div>
        <div className="bo-aksi">
          {ubahId === null ? null : (
            <Button variant="secondary" onClick={batalUbah} disabled={sibuk}>
              Batal ubah
            </Button>
          )}
          <Button variant="primary" type="submit" loading={sibuk} loadingLabel="Menyimpan...">
            {ubahId === null ? "Tambah jenis layanan" : "Simpan perubahan"}
          </Button>
        </div>
      </form>

      {daftar === null && galatMuat === null ? <Skeleton lines={4} /> : null}
      {daftar === null ? null : daftar.length === 0 ? (
        <Alert variant="info" title="Belum ada jenis layanan">
          Daftar masih kosong. Jenis layanan pertama ditambahkan lewat formulir di atas.
        </Alert>
      ) : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel">
            <caption>Jenis layanan di master</caption>
            <thead>
              <tr>
                <th scope="col">Kode</th>
                <th scope="col">Nama</th>
                <th scope="col">Jenis paket korporat</th>
                <th scope="col">PPN</th>
                <th scope="col">Aksi</th>
              </tr>
            </thead>
            <tbody>
              {daftar.map((j) => (
                <tr key={j.service_type_id}>
                  <td>{j.code}</td>
                  <td>{j.name}</td>
                  <td>
                    <Badge tone={j.package_kind === null || j.package_kind === undefined ? "neutral" : "info"}>
                      {labelJenisPaket(j.package_kind)}
                    </Badge>
                  </td>
                  <td>
                    <Badge tone={j.tax_treatment === null || j.tax_treatment === undefined ? "warning" : "neutral"}>
                      {labelPerlakuanPpn(j.tax_treatment)}
                    </Badge>
                  </td>
                  <td>
                    <div className="bo-aksi">
                      <Button
                        variant="secondary"
                        aria-label={`Ubah ${j.name}`}
                        onClick={() => {
                          mulaiUbah(j);
                        }}
                      >
                        Ubah
                      </Button>
                      <Button
                        variant="secondary"
                        aria-label={`Hapus ${j.name}`}
                        onClick={() => {
                          setGalatAksi(null);
                          setInfo(null);
                          setHapus(j);
                        }}
                      >
                        Hapus
                      </Button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {hapus === null ? null : (
        <DialogAlasan
          judul={`Hapus ${hapus.name}?`}
          penjelasan="Jenis layanan ini hilang dari master, dan layanan rekanan atas jenis ini tidak lagi tampil di katalog. Data tetap tersimpan untuk jejak audit."
          labelAksi="Hapus jenis layanan"
          sibuk={sibuk}
          onBatal={() => {
            setHapus(null);
          }}
          onKirim={(alasan) => void hapusSekarang(alasan)}
        />
      )}
    </Halaman>
  );
}
