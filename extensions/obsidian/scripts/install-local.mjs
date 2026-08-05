import { copyFile, mkdir, stat } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const packageRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const releaseFiles = [
  { name: 'main.js', required: true },
  { name: 'manifest.json', required: true },
  { name: 'styles.css', required: false },
];

function vaultArgument(args) {
  const flagIndex = args.indexOf('--vault');
  const value = args[flagIndex + 1];

  if (flagIndex === -1 || !value || value.startsWith('--')) {
    throw new Error('Missing required --vault <path> argument.');
  }

  return value;
}

async function requireDirectory(directory, message) {
  let entry;
  try {
    entry = await stat(directory);
  } catch {
    throw new Error(`${message}: ${directory}`);
  }

  if (!entry.isDirectory()) {
    throw new Error(`${message}: ${directory}`);
  }
}

async function filesToCopy() {
  const availableFiles = [];

  for (const releaseFile of releaseFiles) {
    const sourcePath = path.join(packageRoot, releaseFile.name);
    let entry;
    try {
      entry = await stat(sourcePath);
    } catch {
      if (releaseFile.required) {
        throw new Error(`Missing required build artifact: ${sourcePath}`);
      }
      continue;
    }

    if (!entry.isFile()) {
      throw new Error(`Build artifact is not a file: ${sourcePath}`);
    }

    availableFiles.push({ name: releaseFile.name, sourcePath });
  }

  return availableFiles;
}

async function install() {
  const vaultDirectory = path.resolve(vaultArgument(process.argv.slice(2)));
  await requireDirectory(vaultDirectory, 'Vault path is not a directory');
  await requireDirectory(
    path.join(vaultDirectory, '.obsidian'),
    'Path is not an Obsidian vault; missing .obsidian directory',
  );

  const files = await filesToCopy();
  const targetDirectory = path.join(
    vaultDirectory,
    '.obsidian',
    'plugins',
    'soda-for-obsidian',
  );

  await mkdir(targetDirectory, { recursive: true });
  for (const file of files) {
    await copyFile(file.sourcePath, path.join(targetDirectory, file.name));
  }

  console.log(`Installed Soda for Obsidian to ${targetDirectory}`);
}

install().catch((error) => {
  console.error(`install-local: ${error.message}`);
  process.exitCode = 1;
});
