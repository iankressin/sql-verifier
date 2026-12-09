export class FactoryError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "FactoryError";
  }
}

export class IncompleteParts extends FactoryError {
  constructor(message: string) {
    super(message);
    this.name = "IncompleteParts";
  }
}
