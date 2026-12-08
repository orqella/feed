# Starter feed config

`feed-config-starter.json` is a complete Feed config with three public RSS
sources, nested starter folders, and two saved channels. It contains no
credentials and is safe to share.

## Import it

1. Open Feed.
2. Click **Sources** in the rail footer.
3. Choose **Import config…**.
4. Load `feed-config-starter.json` with the file picker, or paste a direct URL
   to the raw file.
5. Leave **Select all** checked, or uncheck the feeds/channels you do not want.
6. Choose **Import selected**.

Feed creates the `Starter` folder tree, the three feeds, and both channels.
Items appear after the feeds refresh; use **Refresh** to fetch immediately.

## What it demonstrates

- **Feeds** are source configurations. These use the `rss` kind with a public
  feed URL, labels for organization, a refresh interval, and a folder path.
- **Folders** are only navigation. They do not change which items a source
  contributes.
- **Channels** are saved views. `Starter mix` includes all three feeds;
  `Starter AI` narrows membership to the AI-labelled feed and applies a source
  label filter. You can edit either channel later.
- **Source labels** (`rust`, `ai`, `tech`, and `news`) can be used by channel
  label filters. In this example `Starter AI` uses the `ai` label.

## Make your own

Use **Sources → Add source or folder** to create your own feeds and folders, or
use **Export config…** to turn the result into another shareable JSON file.
Custom sources can be tested before saving.

If you have an agent connected to Orqella MCP, it can use the Feed tools to
inspect the catalog, state, and create feeds, channels, and folders. See the
README's agent section.
