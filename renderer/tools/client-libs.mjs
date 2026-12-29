// Fetch a pinned Mojang client and Java libraries for the offline registry generators.
import { execFile } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { mkdir, readFile, rename, rm } from 'node:fs/promises';
import { basename, join } from 'node:path';
import { parseArgs, promisify } from 'node:util';

// From https://piston-meta.mojang.com/mc/game/version_manifest_v2.json
const versions = {
  '26.1.2': 'b3013c0ca7ee49df3f76426290d178dab9bfd01e',
  '26.4.1': '2e78ccd27d8b41f8450ba452a9d47689ee544578',
};

const execute = promisify(execFile);

async function curl(url, dest) {
  await execute('curl', ['--fail', '--silent', '--show-error', '--retry', '3', '--output', dest, '--', url], {
    windowsHide: true,
  });
}

async function checksum(file) {
  const hash = createHash('sha1');
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  return hash.digest('hex');
}

async function fetchChecked(file, { url, sha1 }, download) {
  try {
    if ((await checksum(file)) === sha1) return;
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
  // Let curl restart a partial transfer on retry. Only publish verified files.
  const temp = `${file}.${randomUUID()}.part`;
  try {
    await download(url, temp);
    if ((await checksum(temp)) !== sha1) throw new Error(`Mojang manifest checksum mismatch for ${url}`);
    await rename(temp, file);
  } finally {
    await rm(temp, { force: true });
  }
}

export async function install(version, output, sha1, download = curl) {
  const libs = join(output, `libs${version}`);
  await mkdir(libs, { recursive: true });
  const metadata = join(output, `${version}.json`);
  const url = `https://piston-meta.mojang.com/v1/packages/${sha1}/${version}.json`;
  await fetchChecked(metadata, { url, sha1 }, download);
  const manifest = JSON.parse(await readFile(metadata, 'utf8'));
  await fetchChecked(join(output, `${version}.jar`), manifest.downloads.client, download);

  const pending = manifest.libraries.values();
  async function worker() {
    for (const entry of pending) {
      if (entry.name.includes('natives-') || entry.name.split(':').length !== 3) continue;
      const { artifact } = entry.downloads;
      await fetchChecked(join(libs, basename(artifact.path)), artifact, download);
    }
  }
  await Promise.all(Array.from({ length: 4 }, worker));
}

if (import.meta.main) {
  const usage = `Usage: node client-libs.mjs <${Object.keys(versions).join('|')}> <output>`;
  try {
    const { values, positionals } = parseArgs({
      allowPositionals: true,
      options: { help: { type: 'boolean', short: 'h' } },
    });
    const [version, output] = positionals;
    if (values.help) console.log(usage);
    else if (positionals.length !== 2 || !Object.hasOwn(versions, version)) {
      console.error(usage);
      process.exitCode = 2;
    } else {
      await install(version, output, versions[version]);
    }
  } catch (error) {
    console.error(error.message);
    process.exitCode = String(error.code).startsWith('ERR_PARSE_ARGS_') ? 2 : 1;
  }
}
