//! Built-in Markdown content: the welcome document and the cheat sheet.

pub const WELCOME: &str = r#"# Welcome to dotMDpad

dotMDpad is a friendly **Markdown viewer and editor**. Type on the left, see the result on the right.

## Getting started

- **Open** a file with `Ctrl+O`, or just *drag and drop* a `.md` file onto the window
- **Save** with `Ctrl+S` (or `Ctrl+Shift+S` to save a copy)
- **Print** with `Ctrl+P`. The print dialog also lets you *Save as PDF*
- Switch between **Edit**, **Split** and **Preview** with `Ctrl+1`, `Ctrl+2`, `Ctrl+3`
- Use the toolbar (or `Ctrl+B`, `Ctrl+I`, `Ctrl+K`) to format text
- Find and replace with `Ctrl+F` / `Ctrl+H`

> **Tip:** press Enter at the end of a list item and dotMDpad continues the list for you.
> Press Enter on an empty item to end the list.

## What Markdown can do

### Text

You can write **bold**, *italic*, ~~strikethrough~~ and `inline code`.
Links look like [this](https://commonmark.org/help/).

### Lists

1. First item
2. Second item
   - A nested bullet
   - Another one

### Task lists

- [x] Install dotMDpad
- [ ] Write something great
- [ ] Print it

*You can tick the boxes in the preview, too.*

### Tables

| Shortcut | Action          |
| -------- | --------------- |
| Ctrl+N   | New document    |
| Ctrl+O   | Open a file     |
| Ctrl+S   | Save            |
| Ctrl+P   | Print           |

### Code

```rust
fn main() {
    println!("Hello from dotMDpad!");
}
```

---

Open **Help → Markdown cheat sheet** at any time for a quick reference. Happy writing!
"#;

pub const CHEATSHEET: &str = r#"## Headings

```
# Heading 1
## Heading 2
### Heading 3
```

## Emphasis

```
**bold**   *italic*   ~~strikethrough~~   `code`
```

**bold** · *italic* · ~~strikethrough~~ · `code`

## Lists

```
- bullet          1. numbered        - [ ] task
- bullet          2. numbered        - [x] done
```

## Links & images

```
[link text](https://example.com)
![alt text](picture.png)
```

## Quotes & rules

```
> A quoted paragraph

---
```

> A quoted paragraph

## Code blocks

````
```python
print("hello")
```
````

## Tables

```
| Name | Value |
| ---- | ----: |
| a    |     1 |
```

| Name | Value |
| ---- | ----: |
| a    |     1 |

## Footnotes

```
Some claim.[^1]

[^1]: The source.
```
"#;
