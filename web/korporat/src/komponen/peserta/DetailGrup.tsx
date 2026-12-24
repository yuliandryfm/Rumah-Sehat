"use client";

import { Alert, Button, DataTable, Dialog, EmptyState, Icon, PageHeader, Skeleton, TextField, TwoLineCell } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { useJejakHalaman, type ButirJejakHalaman } from "../JejakHalaman.tsx";
import {
  buatKlienGrup,
  type Gagal,
  type GagalGrup,
  type Grup,
  type KlienGrup,
} from "../../lib/grup/klien.ts";
import { RUTE_DAFTAR_GRUP, RUTE_SESUDAH_HAPUS_GRUP, grupLain, kelasKategoriGrup } from "../../lib/grup/model.ts";
import { buatKlienPeserta, type KlienPeserta, type RingkasanPeserta } from "../../lib/peserta/klien.ts";
import { PANJANG_ALASAN_MAKS, PANJANG_CARI_MAKS, RUTE_DAFTAR_PESERTA, periksaAlasan, rutePeserta, tampilNomorTersamar } from "../../lib/peserta/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { DialogNamaGrup } from "./DialogNamaGrup.tsx";
import { DialogTambahAnggota } from "./DialogTambahAnggota.tsx";

export interface DetailGrupProps {
  readonly csrfToken: string;
  /** ID grup dari URL (tidak dipercaya; server menjawab 404 untuk ID tidak ada, terhapus, atau milik perusahaan lain). */
  readonly id: string;
  /** Hanya untuk test. */
  readonly klien?: KlienGrup;
  readonly klienPeserta?: KlienPeserta;
  readonly arahkan?: (url: string) => void;
  /** Jeda sebelum pencarian anggota dikirim saat mengetik (ms). */
  readonly jedaCari?: number;
}

const arahkanBawaan = (url: string) => {
  window.location.assign(url);
};
const JEDA_CARI_BAWAAN = 300;
const PESERTA: ButirJejakHalaman = { label: "Peserta", href: RUTE_DAFTAR_PESERTA };
const GRUP: ButirJejakHalaman = { label: "Grup", href: RUTE_DAFTAR_GRUP };

function TanpaNilai() {
  return (
    <span className="kp-tanpa-nilai">
      <span aria-hidden="true">—</span>
      <span className="rs-sr-only">Tidak ada</span>
    </span>
  );
}

/**
 * Detail grup (CR-051 P3, US-1919 AC4-AC9; mockup disetujui): kepala dengan "Ganti nama", "Hapus grup", dan "Tambah
 * anggota"; daftar anggota (tampilan, halaman, dan pencarian sama dengan daftar peserta, AC8) dengan nama sebagai
 * tautan ke detail peserta. Baris dengan kotak centang tidak dapat diklik seluruhnya. Memilih anggota memunculkan
 * "Keluarkan dari grup" dengan konfirmasi; peserta tetap ada di daftar peserta dan grup lain. Hapus grup memakai alasan
 * wajib (ADR-003) dan menyebut hanya jumlah anggota: pesanan terkonfirmasi memakai snapshot sendiri, jadi tidak
 * terpengaruh. Grup perusahaan lain tampil sama dengan yang tidak ada (AC9, KU-03).
 */
export function DetailGrup({ csrfToken, id, klien, klienPeserta, arahkan, jedaCari = JEDA_CARI_BAWAAN }: DetailGrupProps) {
  const api = useMemo(() => klien ?? buatKlienGrup(csrfToken), [klien, csrfToken]);
  const apiPeserta = useMemo(() => klienPeserta ?? buatKlienPeserta(csrfToken), [klienPeserta, csrfToken]);
  const pindah = arahkan ?? arahkanBawaan;
  const idCari = useId();
  const idPilihSemua = useId();
  const [grup, setGrup] = useState<Grup | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [anggota, setAnggota] = useState<readonly RingkasanPeserta[] | null>(null);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [galatAnggota, setGalatAnggota] = useState<Gagal | null>(null);
  const [teks, setTeks] = useState("");
  const [cari, setCari] = useState("");
  const [terpilih, setTerpilih] = useState<readonly string[]>([]);
  const [memuat, setMemuat] = useState(false);
  const [info, setInfo] = useState<string | null>(null);
  const [dialog, setDialog] = useState<"ganti" | "hapus" | "tambah" | "keluarkan" | null>(null);
  const [alasan, setAlasan] = useState("");
  const [galatAlasan, setGalatAlasan] = useState<string | null>(null);
  const [galatAksi, setGalatAksi] = useState<GagalGrup | null>(null);
  const [sibukAksi, setSibukAksi] = useState(false);
  const urutan = useRef(0);
  const pesanInfo = useRef<HTMLDivElement>(null);
  const isianAlasan = useRef<HTMLElement | null>(null);
  const nama = grup?.name ?? null;

  const jejak = useMemo<readonly ButirJejakHalaman[] | null>(() => (nama === null ? null : [PESERTA, GRUP, { label: nama }]), [nama]);
  useJejakHalaman(jejak);

  const muatDetail = useCallback(async (): Promise<boolean> => {
    const h = await api.detail(id);
    if (h.ok) {
      setGrup(h.data);
      setGalatMuat(null);
      return true;
    }
    setGalatMuat(h);
    return false;
  }, [api, id]);

  const muatAnggota = useCallback(
    async (q: string) => {
      const nomor = ++urutan.current;
      const h = await api.anggota(id, q === "" ? {} : { q });
      if (nomor !== urutan.current) return;
      if (h.ok) {
        setGalatAnggota(null);
        setAnggota(h.data.items);
        setLanjut(h.data.hasMore ? h.data.nextCursor : null);
      } else {
        setGalatAnggota(h);
        setAnggota(null);
      }
    },
    [api, id],
  );

  useEffect(() => {
    void muatDetail();
  }, [muatDetail]);

  useEffect(() => {
    void muatAnggota(cari);
  }, [muatAnggota, cari]);

  useEffect(() => {
    const t = teks.trim();
    if (t === cari) return undefined;
    const pewaktu = setTimeout(() => {
      setCari(t);
    }, jedaCari);
    return () => {
      clearTimeout(pewaktu);
    };
  }, [teks, cari, jedaCari]);

  useEffect(() => {
    if (info !== null) pesanInfo.current?.focus();
  }, [info]);

  const muatLagi = async () => {
    if (lanjut === null || memuat) return;
    const nomor = urutan.current;
    setMemuat(true);
    const h = await api.anggota(id, { ...(cari === "" ? {} : { q: cari }), cursor: lanjut });
    setMemuat(false);
    if (nomor !== urutan.current) return;
    if (h.ok) {
      setAnggota((lama) => [...(lama ?? []), ...h.data.items]);
      setLanjut(h.data.hasMore ? h.data.nextCursor : null);
    } else setGalatAnggota(h);
  };

  const segarkan = async () => {
    setTerpilih([]);
    await Promise.all([muatDetail(), muatAnggota(cari)]);
  };

  // Galat akses (403) menggantikan layar; 404 dari mana pun = "Data tidak ditemukan" (grup/peserta hilang atau milik lain).
  const galatLayar = [galatMuat, galatAksi].find((g) => g !== null && adalahGalatAkses(g)) ?? null;
  if (galatLayar !== null) return <GalatAkses galat={galatLayar} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembali = (
    <p className="kp-tautan-kembali">
      <Link href={RUTE_DAFTAR_GRUP} prefetch={false}>
        Kembali ke daftar grup
      </Link>
    </p>
  );

  if (galatMuat?.status === 404 || galatAksi?.status === 404) {
    return (
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-halaman">
        <PageHeader title="Data tidak ditemukan" titleId="judul-tidak-ditemukan" description="Halaman atau data ini tidak tersedia untuk akun Anda." />
        {kembali}
      </section>
    );
  }

  if (grup === null) {
    return (
      <section aria-labelledby="judul-detail-grup" className="kp-halaman">
        <PageHeader title="Detail grup" titleId="judul-detail-grup" />
        {galatMuat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Data grup tidak dapat dimuat">
            {galatMuat.pesan}
          </Alert>
        )}
        {kembali}
      </section>
    );
  }

  const tutupDialog = () => {
    if (sibukAksi) return;
    setDialog(null);
  };

  const bukaHapus = () => {
    setAlasan("");
    setGalatAlasan(null);
    setGalatAksi(null);
    setInfo(null);
    setDialog("hapus");
  };

  const hapus = async () => {
    if (sibukAksi) return;
    const salah = periksaAlasan(alasan);
    if (salah !== null) {
      setGalatAlasan(salah);
      isianAlasan.current?.focus();
      return;
    }
    setGalatAlasan(null);
    setGalatAksi(null);
    setSibukAksi(true);
    const h = await api.hapus(grup.corporate_participant_group_id, alasan.trim());
    if (h.ok) {
      pindah(RUTE_SESUDAH_HAPUS_GRUP);
      return;
    }
    setSibukAksi(false);
    if (h.status === 404 || h.status === 403 || h.status === 401) {
      setDialog(null);
      setGalatAksi(h);
      return;
    }
    const g = h.isian["delete_reason"];
    if (g !== undefined) {
      setGalatAlasan(g);
      isianAlasan.current?.focus();
    } else setGalatAksi(h);
  };

  const keluarkan = async () => {
    if (sibukAksi || terpilih.length === 0) return;
    setSibukAksi(true);
    setGalatAksi(null);
    const h = await api.keluarkanAnggota(grup.corporate_participant_group_id, terpilih);
    setSibukAksi(false);
    if (h.ok) {
      setDialog(null);
      setInfo(`${String(h.data.changed_count)} anggota dikeluarkan dari grup. Pesertanya tetap ada di daftar peserta.`);
      await segarkan();
      return;
    }
    setDialog(null);
    setGalatAksi(h);
  };

  const semuaTercentang = anggota !== null && anggota.length > 0 && anggota.every((p) => terpilih.includes(p.corporate_participant_id));
  const alihSemua = (centang: boolean) => {
    const idHalaman = (anggota ?? []).map((p) => p.corporate_participant_id);
    setTerpilih((s) => (centang ? [...new Set([...s, ...idHalaman])] : s.filter((x) => !idHalaman.includes(x))));
  };
  const alihSatu = (pid: string, centang: boolean) => {
    setTerpilih((s) => (centang ? [...s, pid] : s.filter((x) => x !== pid)));
  };
  const gid = grup.corporate_participant_group_id;
  const adaAnggota = grup.member_count > 0;
  const namaTerpilih = terpilih.map((pid) => anggota?.find((p) => p.corporate_participant_id === pid)?.full_name).filter((n): n is string => n !== undefined);
  // Satu: nama itu; tepat dua: kedua nama; lebih: nama pertama dan sisanya (KEPUTUSAN-1518).
  const sebutTerpilih =
    namaTerpilih.length === 0
      ? "Anggota terpilih"
      : terpilih.length === 1
        ? (namaTerpilih[0] ?? "")
        : terpilih.length === 2 && namaTerpilih.length === 2
          ? `${namaTerpilih[0] ?? ""} dan ${namaTerpilih[1] ?? ""}`
          : `${namaTerpilih[0] ?? ""} dan ${String(terpilih.length - 1)} anggota lainnya`;
  const sebagian = terpilih.length > 0 && !semuaTercentang && (anggota ?? []).some((p) => terpilih.includes(p.corporate_participant_id));

  return (
    <section aria-labelledby="judul-detail-grup" className="kp-halaman">
      <PageHeader
        title={grup.name}
        titleId="judul-detail-grup"
        description={`${String(grup.member_count)} anggota · Terakhir diubah ${formatWib(grup.updated_at)}`}
        actions={
          <>
            <Button
              variant="secondary"
              onClick={() => {
                setInfo(null);
                setGalatAksi(null);
                setDialog("ganti");
              }}
            >
              <Icon name="edit" />
              Ganti nama
            </Button>
            <Button variant="secondary" className="kp-btn-bahaya-garis" onClick={bukaHapus}>
              <Icon name="delete" />
              Hapus grup
            </Button>
            <Button
              onClick={() => {
                setInfo(null);
                setDialog("tambah");
              }}
            >
              <Icon name="add" />
              Tambah anggota
            </Button>
          </>
        }
      />
      {info === null ? null : (
        <div ref={pesanInfo} tabIndex={-1} className="kp-fokus-pesan">
          <Alert variant="success" title="Berhasil">
            {info}
          </Alert>
        </div>
      )}
      {galatAksi === null || dialog !== null ? null : (
        <Alert variant="danger" title="Perubahan belum disimpan">
          {galatAksi.pesan}
        </Alert>
      )}
      {!adaAnggota && cari === "" && galatAnggota === null && anggota !== null ? (
        <div className="kp-panel kp-panel--tabel">
          <EmptyState
            title="Grup ini belum punya anggota"
            titleId="judul-grup-tanpa-anggota"
            icon="group"
            description="Tambahkan karyawan dari daftar peserta perusahaan Anda. Grup tanpa anggota tidak dapat dipilih saat membuat pesanan."
            action={
              <Button
                onClick={() => {
                  setDialog("tambah");
                }}
              >
                Tambah anggota
              </Button>
            }
          />
        </div>
      ) : (
        <div className="kp-panel kp-panel--tabel">
          <form
            role="search"
            aria-label="Cari anggota"
            className="kp-toolbar"
            onSubmit={(e) => {
              e.preventDefault();
              setCari(teks.trim());
            }}
          >
            <div className="kp-cari">
              <Icon name="search" className="kp-cari__ikon" />
              <label htmlFor={idCari} className="rs-sr-only">
                Cari anggota
              </label>
              <input
                id={idCari}
                type="search"
                className="rs-field__input kp-cari__isian"
                placeholder="Cari nama, email, nomor HP, atau nomor induk karyawan"
                autoComplete="off"
                maxLength={PANJANG_CARI_MAKS}
                value={teks}
                onChange={(e) => {
                  setTeks(e.target.value);
                }}
              />
            </div>
          </form>
          {terpilih.length === 0 ? null : (
            <div className="kp-bar-pilih" role="status">
              <span>{terpilih.length} anggota dipilih</span>
              <span className="kp-grow" />
              <Button
                variant="secondary"
                onClick={() => {
                  setGalatAksi(null);
                  setDialog("keluarkan");
                }}
              >
                Keluarkan dari grup
              </Button>
              <Button
                variant="text"
                onClick={() => {
                  setTerpilih([]);
                }}
              >
                Batal pilih
              </Button>
            </div>
          )}
          {galatAnggota === null ? null : (
            <div className="kp-panel__isi">
              <Alert variant="danger" title="Anggota grup tidak dapat dimuat">
                {galatAnggota.pesan}
              </Alert>
            </div>
          )}
          {anggota === null && galatAnggota === null ? (
            <div className="kp-panel__isi">
              <Skeleton lines={4} />
            </div>
          ) : null}
          {anggota !== null && anggota.length === 0 ? (
            <EmptyState
              title="Tidak ada anggota yang cocok"
              titleId="judul-anggota-tidak-cocok"
              icon="search"
              description="Periksa ejaan, atau cari dengan email, nomor HP, atau nomor induk karyawan."
              action={
                <Button
                  variant="secondary"
                  onClick={() => {
                    setTeks("");
                    setCari("");
                  }}
                >
                  Hapus pencarian
                </Button>
              }
            />
          ) : null}
          {anggota !== null && anggota.length > 0 ? (
            <DataTable framed={false} className="rs-tabel-ringkas kp-tabel-ringkas" caption={`Anggota grup ${grup.name}, urut nama`}>
              <thead>
                <tr>
                  <th scope="col" className="kp-kol-centang">
                    <input
                      id={idPilihSemua}
                      type="checkbox"
                      className="rs-check__input"
                      aria-label="Pilih semua anggota di halaman ini"
                      checked={semuaTercentang}
                      ref={(el) => {
                        if (el !== null) el.indeterminate = sebagian;
                      }}
                      onChange={(e) => {
                        alihSemua(e.target.checked);
                      }}
                    />
                  </th>
                  <th scope="col">Nama</th>
                  <th scope="col" className="rs-kol-lebar">
                    Email
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Nomor HP
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Juga di grup
                  </th>
                </tr>
              </thead>
              <tbody>
                {anggota.map((p) => {
                  const pid = p.corporate_participant_id;
                  const centang = terpilih.includes(pid);
                  const lain = grupLain(p.groups, gid);
                  const email = p.email_masked === null || p.email_masked === undefined || p.email_masked === "" ? <TanpaNilai /> : p.email_masked;
                  const hp = p.phone_masked === null || p.phone_masked === undefined || p.phone_masked === "" ? <TanpaNilai /> : tampilNomorTersamar(p.phone_masked);
                  const grupLainnya = (label?: string) =>
                    lain.length === 0 ? (
                      <TanpaNilai />
                    ) : (
                      <ul className="kp-butir-daftar kp-butir-daftar--rapat" {...(label === undefined ? {} : { "aria-label": label })}>
                        {lain.map((g) => (
                          <li key={g.corporate_participant_group_id} className={`kp-chip ${kelasKategoriGrup(g.name)}`}>
                            {g.name}
                          </li>
                        ))}
                      </ul>
                    );
                  return (
                    <tr key={pid} {...(centang ? { "data-terpilih": "" } : {})}>
                      <td className="kp-kol-centang">
                        <input
                          type="checkbox"
                          className="rs-check__input"
                          aria-label={`Pilih ${p.full_name}`}
                          checked={centang}
                          onChange={(e) => {
                            alihSatu(pid, e.target.checked);
                          }}
                        />
                      </td>
                      <td>
                        <TwoLineCell
                          primary={
                            <Link className="kp-tautan-nama" href={rutePeserta(pid)} prefetch={false}>
                              {p.full_name}
                            </Link>
                          }
                          secondary={
                            p.employee_number === null || p.employee_number === undefined || p.employee_number === "" ? (
                              <>
                                No. induk <TanpaNilai />
                              </>
                            ) : (
                              `No. induk ${p.employee_number}`
                            )
                          }
                        />
                        {/* Ponsel (TD-1140, KEPUTUSAN-2220): kolom sekunder tampil berlabel di bawah nama; CSS menampilkan salah satunya. */}
                        <dl className="rs-ringkas-ponsel">
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Email</dt>
                            <dd>{email}</dd>
                          </div>
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Nomor HP</dt>
                            <dd className="kp-angka">{hp}</dd>
                          </div>
                          <div className="rs-ringkas-ponsel__penuh">
                            <dt>Juga di grup</dt>
                            <dd>{grupLainnya()}</dd>
                          </div>
                        </dl>
                      </td>
                      <td className="rs-kol-lebar">{email}</td>
                      <td className="kp-angka rs-kol-lebar">{hp}</td>
                      <td className="rs-kol-lebar">{grupLainnya("Grup lain")}</td>
                    </tr>
                  );
                })}
              </tbody>
            </DataTable>
          ) : null}
        </div>
      )}
      {lanjut === null ? null : (
        <p className="kp-baris-aksi">
          <Button variant="secondary" onClick={() => void muatLagi()} loading={memuat} loadingLabel="Memuat...">
            Muat lebih banyak
          </Button>
        </p>
      )}

      <DialogNamaGrup
        buka={dialog === "ganti"}
        judul="Ganti nama grup"
        tombol="Simpan"
        namaAwal={grup.name}
        simpan={(n) => api.gantiNama(gid, grup.version, n)}
        tutup={tutupDialog}
        berhasil={(g) => {
          setGrup(g);
          setDialog(null);
          setInfo("Nama grup disimpan.");
        }}
        muatUlang={async () => {
          if (await muatDetail()) {
            setDialog(null);
            setInfo("Data terbaru sudah dimuat. Ulangi perubahan Anda bila masih diperlukan.");
          }
        }}
        galatLain={(g) => {
          setDialog(null);
          setGalatAksi(g);
        }}
      />

      <DialogTambahAnggota
        buka={dialog === "tambah"}
        grupId={gid}
        grupNama={grup.name}
        klienPeserta={apiPeserta}
        klienGrup={api}
        tutup={tutupDialog}
        berhasil={(h) => {
          setDialog(null);
          setInfo(`${String(h.changed_count)} peserta ditambahkan ke grup.`);
          void segarkan();
        }}
        galatLain={(g) => {
          setDialog(null);
          setGalatAksi(g);
        }}
      />

      <Dialog
        open={dialog === "keluarkan"}
        role="alertdialog"
        title={`Keluarkan ${String(terpilih.length)} anggota dari ${grup.name}?`}
        description={`${sebutTerpilih} tidak lagi masuk grup ini. Mereka tetap ada di daftar Peserta dan di grup lain. Pesanan yang sudah dikonfirmasi tidak berubah.`}
        dismissible={!sibukAksi}
        onClose={tutupDialog}
        actions={
          <>
            <Button variant="secondary" onClick={tutupDialog} disabled={sibukAksi}>
              Batal
            </Button>
            <Button variant="destructive" loading={sibukAksi} loadingLabel="Mengeluarkan..." onClick={() => void keluarkan()}>
              Keluarkan {terpilih.length} anggota
            </Button>
          </>
        }
      />

      <Dialog
        open={dialog === "hapus"}
        role="alertdialog"
        title={`Hapus grup ${grup.name}?`}
        description={`Grup tidak tampil lagi di daftar dan tidak dapat dipilih untuk pesanan baru. ${String(grup.member_count)} anggotanya tidak ikut terhapus: mereka tetap ada di daftar Peserta dan di grup lain. Pesanan yang sudah dikonfirmasi tidak berubah.`}
        dismissible={!sibukAksi}
        onClose={tutupDialog}
        initialFocusRef={isianAlasan}
        actions={
          <>
            <Button variant="secondary" onClick={tutupDialog} disabled={sibukAksi}>
              Batal
            </Button>
            <Button variant="destructive" loading={sibukAksi} loadingLabel="Menghapus..." onClick={() => void hapus()}>
              Hapus grup
            </Button>
          </>
        }
      >
        <div
          ref={(el) => {
            isianAlasan.current = el?.querySelector("input") ?? null;
          }}
        >
          <TextField
            label="Alasan penghapusan"
            name="delete_reason"
            autoComplete="off"
            required
            hint="Wajib, paling banyak 500 karakter. Misalnya: grup digabung dengan grup lain."
            value={alasan}
            onChange={(e) => {
              setAlasan(e.target.value);
              setGalatAlasan(null);
            }}
            {...(galatAlasan === null ? {} : { error: galatAlasan })}
          />
          <p className="kp-penghitung kp-kecil kp-tanpa-nilai">
            {Array.from(alasan.trim()).length}/{PANJANG_ALASAN_MAKS}
          </p>
        </div>
        {galatAksi === null ? null : (
          <Alert variant="danger" title="Grup belum dihapus">
            {galatAksi.pesan}
          </Alert>
        )}
      </Dialog>
    </section>
  );
}
