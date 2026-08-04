import { Plugin } from 'obsidian';

export default class SodaForObsidianPlugin extends Plugin {
  onload() {
    console.log(`Soda for Obsidian ${this.manifest.version} loaded`);
  }

  onunload() {}
}
