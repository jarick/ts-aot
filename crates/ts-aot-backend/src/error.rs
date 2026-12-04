use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendError {
    NotImplemented(&'static str),
    Internal(String),
    UndecidableNullishComparison {
        code: &'static str,
        message: String,
    },
    EscapingThisCapture {
        code: &'static str,
        message: &'static str,
    },
    UnrepresentableStructGlobalDefault {
        name: String,
        initializer: &'static str,
    },
    UnrepresentableJsNumberResult {
        operator: &'static str,
    },
    UnrepresentableOptionalArithmetic {
        code: &'static str,
        operator: &'static str,
        operand: &'static str,
    },
    UnrepresentableAbsentValue {
        code: &'static str,
        message: &'static str,
    },
    NonStaticGeneratorBody {
        code: &'static str,
        message: &'static str,
    },
    IntegerLiteralOutOfRange {
        code: &'static str,
        message: String,
    },
}

impl BackendError {
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::UndecidableNullishComparison { code, .. }
            | Self::EscapingThisCapture { code, .. }
            | Self::UnrepresentableAbsentValue { code, .. }
            | Self::UnrepresentableOptionalArithmetic { code, .. }
            | Self::IntegerLiteralOutOfRange { code, .. }
            | Self::NonStaticGeneratorBody { code, .. } => code,
            Self::NotImplemented(_)
            | Self::Internal(_)
            | Self::UnrepresentableStructGlobalDefault { .. }
            | Self::UnrepresentableJsNumberResult { .. } => "E0300",
        }
    }

    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::NotImplemented(reason) => format!(
                "ts-aot-backend emission is not yet implemented for non-empty MIR: {reason}"
            ),
            Self::Internal(msg) => format!("ts-aot-backend internal error: {msg}"),
            Self::UndecidableNullishComparison { message, .. }
            | Self::IntegerLiteralOutOfRange { message, .. } => message.clone(),
            Self::UnrepresentableAbsentValue { message, .. }
            | Self::EscapingThisCapture { message, .. }
            | Self::NonStaticGeneratorBody { message, .. } => (*message).to_string(),
            Self::UnrepresentableStructGlobalDefault { name, initializer } => format!(
                "the initializer of struct-typed global `{name}` is {initializer}, which cannot \
                 be represented as the lazy default of that struct; reading the global would \
                 otherwise yield a zero-initialized struct. Change the initializer to a \
                 non-constant expression that produces the struct (for example `new C()`), or \
                 declare the global as `<struct> | null`; a constant initializer is rejected in \
                 module mode as well, so it does not help to move it into the module body that \
                 runs through `__tla_main`"
            ),
            Self::UnrepresentableOptionalArithmetic {
                operator, operand, ..
            } => format!(
                "`{operator}` cannot combine an optional value: the {operand} may be `undefined` \
                 or `null`, and the AOT target represents such a value as `Option<T>`, which has \
                 no arithmetic operator in Rust; handle the nullish case first (for example with \
                 `x!` after a check, or by narrowing the operand's type)"
            ),
            Self::UnrepresentableJsNumberResult { operator } => format!(
                "the `{operator}` operator always produces a JavaScript number, which may be \
                 fractional, NaN, or infinite, but this program never mentions the `number` type \
                 and the surrounding type is an integer Rust type that cannot represent any of \
                 those values; declare the value that receives the `{operator}` result as \
                 `number`, or remove the integer-only `{operator}`"
            ),
        }
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UndecidableNullishComparison { .. }
            | Self::EscapingThisCapture { .. }
            | Self::UnrepresentableStructGlobalDefault { .. }
            | Self::UnrepresentableJsNumberResult { .. }
            | Self::UnrepresentableAbsentValue { .. }
            | Self::IntegerLiteralOutOfRange { .. }
            | Self::NonStaticGeneratorBody { .. }
            | Self::UnrepresentableOptionalArithmetic { .. } => {
                write!(f, "{}: {}", self.code(), self.message())
            }
            _ => write!(f, "{}", self.message()),
        }
    }
}

impl std::error::Error for BackendError {}
