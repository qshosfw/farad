<div align="center">

<img src="../dock/assets/icons/org.farad.Dock.svg" alt="Farad Keys" width="72" height="72" />

# `keys/` — Release-Signing Trust Store

**Public LMS-Ascon verification keys accepted for signed `.xfw` firmware releases.**

[![Signing](https://img.shields.io/badge/Signature-LMS--Ascon-22c55e)](#keys--release-signing-trust-store)
[![Public Only](https://img.shields.io/badge/Store-Public%20Keys%20Only-1f6feb)](trusted-keys.json)

<sub>
  <a href="../README.md">← Back to Farad</a> ·
  <a href="../specs/SECURITY.md">Security Spec</a> ·
  <a href="../SECURITY.md">Security Policy</a>
</sub>

</div>

---

[`trusted-keys.json`](trusted-keys.json) lists the **public** LMS-Ascon keys that `./farad xfw verify` and `./farad upgrade` accept for signed `.xfw` releases, each scoped to release channels (`stable`, `beta`, `nightly`) and revocable.

```bash
./farad xfw trust add --key-file <key.json> --channels stable,beta,nightly
./farad xfw verify target/dist/farad-*.xfw --trust-store keys/trusted-keys.json
```

> [!IMPORTANT]
> Private keys are never committed (ignored via `.gitignore`). CI signs releases using keys held in repository secrets.

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../specs/SECURITY.md">Security Spec</a> · <a href="../specs/BACKPLANE.md">BACKPLANE (.xfw)</a> · <a href="../tools/README.md">Tools</a></sub>
</div>
