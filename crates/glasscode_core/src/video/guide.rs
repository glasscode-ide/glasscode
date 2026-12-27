//! The guide an agent follows to make a film: Glasscode's own steps, then what the engine says of
//! comedy, of the storyboard's format and of everything a scene can hold. The steps are ours
//! because the engine's own skill speaks of its scripts, which a session here cannot run.

use super::Engine;

/// The steps, in the words an agent reads.
pub const STEPS: &str = "\
# Make a film with Glasscode

You write a storyboard, one JSON file. Glasscode draws it, reads it aloud and keeps the film. Run only the `glasscode video` commands below: they start the engine for you. `<storyboard>` is the path of your JSON file. It must lie in `.show-me-how/` of your worktree, in a folder of its own.

This guide is long, and some shells leave out the middle of a long answer. If yours says that it shortened this one, run `glasscode video guide` again with its output sent to a file in that folder, guide.md, and read the file in two or three parts, before you write anything: what a storyboard can hold is in the middle.

1. Read the brief. Write down the one sentence a viewer must repeat, three to six facts each with the file, line or commit that proves it, the physical metaphor, and the gotcha. Nothing goes in the script that is not on that list.
2. Write the storyboard, with `\"length\"` as given, in seconds.
3. Run `glasscode video lint <storyboard>` until it is clean.
4. Run `glasscode video preview <storyboard>`, open the sheet it names, and fix what does not read. Draw at most three full sheets; `--at 3.2,7` draws single moments.
5. Run `glasscode video render <storyboard>`, with the `--voice` your first message names, if it names one. It takes a few minutes and answers with the film's id. If your shell stops long commands, add `--detach`: the command then prints an id at once, and `glasscode wait <id>` says how far the film is until it is ready.
   - When it says that it waits for the person to look at the storyboard, do not wait with it: go on with step 6 and end your turn. Glasscode makes the film once they agree, and tells you when they want something changed.
   - When it answers `Not rendered, the person asks: …`, those are the person's own words. Change the storyboard as they ask, go through steps 3 and 4 again, then render it again.
6. End with the sentence the film teaches and the sources, one per line.

## A walkthrough in chapters

One film runs 300 seconds at most. Split it only when your first message gives `\"length\": 300` and the facts of step 1 need more than that. One film that leaves something out is better than two thin ones. Then:

- Write two to four storyboards in the same folder, storyboard-1.json to storyboard-4.json, each at most 300 seconds long and with one sentence of its own to remember.
- Give each a title that says what this chapter shows, such as \"How the cache forgets\". No number and no \"part 2\": Glasscode says which chapter it is.
- The first chapter says what the whole story is about, and each later one takes up where the last one ended, in one line. The metaphor and the characters stay the same.
- Take them through steps 3 to 5 one after the other, in order, and say which one it is when you render: `glasscode video render <storyboard> --chapter 2/3`. To change one later, render only that one, with the same `--chapter`. With the last one there, the walkthrough is ready.
";

/// The engine's own references, in the order they are read.
const REFERENCES: [(&str, &str); 3] = [("How a film is funny", "comedy.md"), ("The storyboard's format", "storyboard.md"), ("An example storyboard", "example.storyboard.json")];

/// The whole guide. The references come from the engine that will read the storyboard, so the two
/// always agree.
pub fn guide(engine: &Engine) -> Result<String, String> {
    let folder = engine.dir.join("skills").join("video").join("references");
    let mut out = STEPS.to_string();
    for (title, file) in REFERENCES {
        let text = std::fs::read_to_string(folder.join(file)).map_err(|error| format!("The film engine's {file} could not be read: {error}."))?;
        let text = text.trim();
        // A Markdown fence keeps the example apart from the words around it.
        let text = if file.ends_with(".json") { format!("```json\n{text}\n```") } else { text.to_string() };
        out.push_str(&format!("\n---\n\n# {title}\n\n{text}\n"));
    }
    let catalog = engine.catalog().map_err(|failure| format!("The film engine's catalog could not be read: {failure}."))?;
    out.push_str(&format!("\n---\n\n# Everything a storyboard can use\n\n{}\n", catalog.trim()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::stand_in::StandIn;

    #[test]
    fn the_steps_name_each_command_in_the_order_it_is_used() {
        let at: Vec<usize> = ["1. Read the brief", "`glasscode video lint <storyboard>`", "`glasscode video preview <storyboard>`", "`glasscode video render <storyboard>`", "add `--detach`", "`glasscode wait <id>`", "6. End with the sentence"].iter().map(|words| STEPS.find(words).expect(words)).collect();
        assert!(at.is_sorted());
        assert!(!STEPS.contains(".mjs"), "an agent never runs the engine itself");
    }

    /// What the app answers is what the guide speaks of, and the commands it names are ones there are.
    #[test]
    fn the_steps_speak_of_the_first_look_and_of_chapters() {
        use crate::control::Reply;
        let Reply::Done { text, .. } = crate::video::answers::asked("shorter") else { panic!() };
        assert!(STEPS.contains("`Not rendered, the person asks: …`") && text.starts_with("Not rendered, the person asks: shorter"));
        assert!(STEPS.contains(&format!("at most {} seconds", crate::video::films::Length::Walkthrough.seconds())));
        assert!(STEPS.contains("two to four storyboards") && crate::video::films::CHAPTERS == 4);
        let part = STEPS.split("--chapter ").nth(1).unwrap().split('`').next().unwrap();
        assert_eq!(crate::video::films::Part::parse(part).unwrap().words(), "chapter 2 of 3");
    }

    #[test]
    fn the_guide_is_the_steps_then_the_references_then_the_catalog() {
        let stand_in = StandIn::new();
        let engine = stand_in.engine();
        assert!(guide(&engine).unwrap_err().starts_with("The film engine's comedy.md could not be read"));
        let folder = stand_in.dir().join("skills").join("video").join("references");
        std::fs::create_dir_all(&folder).unwrap();
        for (_, file) in REFERENCES {
            std::fs::write(folder.join(file), format!("what {file} says\n")).unwrap();
        }
        let text = guide(&engine).unwrap();
        assert!(text.starts_with(STEPS));
        let at: Vec<usize> = ["what comedy.md says", "what storyboard.md says", "```json\nwhat example.storyboard.json says\n```", "## Characters"].iter().map(|words| text.find(words).expect(words)).collect();
        assert!(at.is_sorted(), "{text}");
    }
}
