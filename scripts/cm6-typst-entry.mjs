import * as cmState from '@codemirror/state';
import * as cmView from '@codemirror/view';
import * as cmCommands from '@codemirror/commands';
import {
  StreamLanguage,
  syntaxHighlighting,
  HighlightStyle,
  bracketMatching,
} from '@codemirror/language';
import { tags } from '@lezer/highlight';

const TYPST_KEYWORDS = new Set([
  'let',
  'set',
  'show',
  'import',
  'include',
  'if',
  'else',
  'for',
  'while',
  'return',
  'break',
  'continue',
  'context',
  'in',
  'not',
  'and',
  'or',
  'none',
  'auto',
  'true',
  'false',
  'as',
]);

const typstStreamParser = {
  name: 'typst',
  startState() {
    return {
      blockCommentDepth: 0,
      inRawBlock: false,
      inMath: false,
      inString: false,
      inCodeHash: false,
    };
  },
  copyState(state) {
    return { ...state };
  },
  token(stream, state) {
    // Nested block comments /* ... */
    if (state.blockCommentDepth > 0) {
      while (!stream.eol()) {
        if (stream.match('/*')) {
          state.blockCommentDepth += 1;
        } else if (stream.match('*/')) {
          state.blockCommentDepth -= 1;
          if (state.blockCommentDepth === 0) break;
        } else {
          stream.next();
        }
      }
      return 'comment';
    }

    // Fenced raw blocks ``` ... ```
    if (state.inRawBlock) {
      if (stream.match('```')) {
        state.inRawBlock = false;
      } else {
        while (!stream.eol() && !stream.match('```', false)) {
          stream.next();
        }
      }
      return 'monospace';
    }

    // Double-quoted strings "..."
    if (state.inString) {
      while (!stream.eol()) {
        const ch = stream.next();
        if (ch === '\\') {
          stream.next();
        } else if (ch === '"') {
          state.inString = false;
          break;
        }
      }
      return 'string';
    }

    // Math mode $ ... $
    if (state.inMath) {
      if (stream.match('//')) {
        stream.skipToEnd();
        return 'comment';
      }
      if (stream.eat('\\')) {
        stream.next();
        return 'atom';
      }
      if (stream.eat('"')) {
        state.inString = true;
        while (!stream.eol()) {
          const ch = stream.next();
          if (ch === '\\') stream.next();
          else if (ch === '"') {
            state.inString = false;
            break;
          }
        }
        return 'string';
      }
      if (stream.eat('$')) {
        state.inMath = false;
        return 'atom';
      }
      stream.next();
      return 'atom';
    }

    // Line-start constructs
    if (stream.sol()) {
      if (stream.match(/^\s*=+\s+/)) {
        stream.skipToEnd();
        return 'heading';
      }
      if (stream.match(/^\s*(?:[-+]|[0-9]+\.)\s+/)) {
        return 'punctuation';
      }
    }

    if (stream.eatSpace()) {
      return null;
    }

    // Comments
    if (stream.match('//')) {
      stream.skipToEnd();
      return 'comment';
    }
    if (stream.match('/*')) {
      state.blockCommentDepth = 1;
      while (!stream.eol()) {
        if (stream.match('/*')) {
          state.blockCommentDepth += 1;
        } else if (stream.match('*/')) {
          state.blockCommentDepth -= 1;
          if (state.blockCommentDepth === 0) break;
        } else {
          stream.next();
        }
      }
      return 'comment';
    }

    // Fenced or inline raw code
    if (stream.match('```')) {
      state.inRawBlock = true;
      return 'monospace';
    }
    if (stream.eat('`')) {
      while (!stream.eol()) {
        if (stream.eat('`')) break;
        stream.next();
      }
      return 'monospace';
    }

    // Math delimiter
    if (stream.eat('$')) {
      state.inMath = true;
      return 'atom';
    }

    // Strings
    if (stream.eat('"')) {
      state.inString = true;
      while (!stream.eol()) {
        const ch = stream.next();
        if (ch === '\\') stream.next();
        else if (ch === '"') {
          state.inString = false;
          break;
        }
      }
      return 'string';
    }

    // Hash directives (#let, #set, #pic, #callout, etc.)
    if (stream.eat('#')) {
      if (stream.match(/[a-zA-Z_][a-zA-Z0-9_-]*/)) {
        const word = stream.current().slice(1);
        if (TYPST_KEYWORDS.has(word)) {
          return 'keyword';
        }
        return 'variableName.special';
      }
      return 'punctuation';
    }

    // Labels <foo-bar> and references @foo-bar
    if (stream.match(/<[a-zA-Z_][a-zA-Z0-9_.:-]*>/)) {
      return 'labelName';
    }
    if (stream.match(/@[a-zA-Z_][a-zA-Z0-9_.:-]*/)) {
      return 'labelName';
    }

    // Strong *...* and emphasis _..._
    if (stream.match(/\*[^*\n\\]+\*/)) {
      return 'strong';
    }
    if (stream.match(/(^|[\s(])_[^_\n\\]+_(?=[\s).,;:!?]|$)/)) {
      return 'emphasis';
    }

    // Numbers with optional Typst units
    if (stream.match(/[0-9]+(?:\.[0-9]+)?(?:pt|mm|cm|in|em|ex|fr|deg|rad|%|s|ms)?\b/)) {
      return 'number';
    }
    if (stream.match(/[0-9]+(?:\.[0-9]+)?%/)) {
      return 'number';
    }

    // Keywords inside code/argument blocks
    if (stream.match(/[a-zA-Z_][a-zA-Z0-9_-]*/)) {
      const word = stream.current();
      if (word === 'true' || word === 'false' || word === 'none' || word === 'auto') {
        return 'number';
      }
      if (stream.peek() === ':') {
        return 'propertyName';
      }
      return null;
    }

    stream.next();
    return null;
  },
};

const typstLanguage = StreamLanguage.define(typstStreamParser);

const typstHighlightStyle = HighlightStyle.define([
  { tag: tags.heading, color: 'var(--cm-heading)', fontWeight: '700' },
  { tag: tags.keyword, color: 'var(--cm-keyword)', fontWeight: '600' },
  { tag: tags.special(tags.variableName), color: 'var(--cm-func)' },
  { tag: tags.atom, color: 'var(--cm-math)' },
  { tag: tags.string, color: 'var(--cm-string)' },
  { tag: tags.comment, color: 'var(--cm-comment)', fontStyle: 'italic' },
  { tag: tags.monospace, color: 'var(--cm-raw)' },
  { tag: tags.number, color: 'var(--cm-number)' },
  { tag: tags.labelName, color: 'var(--cm-label)' },
  { tag: tags.propertyName, color: 'var(--cm-func)' },
  { tag: tags.strong, color: 'var(--cm-strong)', fontWeight: '700' },
  { tag: tags.emphasis, color: 'var(--cm-em)', fontStyle: 'italic' },
]);

export function typstLanguageExtension() {
  return [typstLanguage, syntaxHighlighting(typstHighlightStyle)];
}

export { cmState, cmView, cmCommands, bracketMatching };
