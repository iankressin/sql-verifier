use sqlws_ir::NumericParseError;

#[derive(Debug)]
pub(super) struct Cursor<'a> {
    rest: &'a [u8],
}

impl<'a> Cursor<'a> {
    pub(super) const fn new(text: &'a [u8]) -> Self {
        Self { rest: text }
    }

    pub(super) fn peek(&self) -> Option<u8> {
        self.rest.first().copied()
    }

    pub(super) fn peek_is(&self, accepts: impl Fn(u8) -> bool) -> bool {
        self.peek().is_some_and(accepts)
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    pub(super) fn bump(&mut self) {
        if let [_, tail @ ..] = self.rest {
            self.rest = tail;
        }
    }

    pub(super) fn eat(&mut self, byte: u8) -> bool {
        if self.peek() != Some(byte) {
            return false;
        }
        self.bump();
        true
    }

    pub(super) fn eat_ignore_case(&mut self, byte: u8) -> bool {
        self.eat(byte.to_ascii_lowercase()) || self.eat(byte.to_ascii_uppercase())
    }

    /// Consumes the underscore under the cursor.
    ///
    /// # Errors
    /// Returns [`NumericParseError::InvalidSyntax`] unless a digit accepted by `is_digit` follows.
    pub(super) fn skip_underscore(
        &mut self,
        is_digit: impl Fn(u8) -> bool,
    ) -> Result<(), NumericParseError> {
        self.bump();
        // PostgreSQL numeric_in accepts an underscore only when a digit of the same base follows.
        if self.peek_is(is_digit) { Ok(()) } else { Err(NumericParseError::InvalidSyntax) }
    }
}
