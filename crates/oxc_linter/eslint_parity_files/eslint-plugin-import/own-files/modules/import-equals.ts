export import a = require('./types');
import b = require('./types');
export { b };
export import c = b.D;
